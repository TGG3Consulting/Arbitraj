//! Привязка раннего депозита Poloniex к выводу Gate. Состояние переживает перезапуск.
//! Первый обычный путь (штатный статус Gate) закрывает возможность раннего
//! зачёта другого вывода по той же транзакции. Для пакетной транзакции
//! после раннего зачёта каждому другому выводу требуется отдельная запись.
use crate::storage::ledger_db::LedgerDb;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Owner {
    pub sender_account: String,
    pub withdrawal: String,
    pub deal: String,
}

#[derive(Default, Serialize, Deserialize)]
struct Seen {
    normal: bool,
    receipts: Vec<(Owner, String)>,
}

/// receipt = None — вызов перед обычным зачислением по хешу окончательного вывода.
/// Одна транзакция учёта защищает параллельные вызовы и повтор после рестарта.
pub(super) async fn accept(
    db: &LedgerDb,
    network: &str,
    tx: &str,
    owner: &Owner,
    receipt: Option<&str>,
) -> Result<bool, String> {
    let key = serde_json::to_string(&("poloniex", network, crate::gateway::tx_hash::norm(tx)))
        .map_err(|e| e.to_string())?;
    let receipt_key = receipt
        .map(|id| serde_json::to_string(&("poloniex", id)))
        .transpose()
        .map_err(|e| e.to_string())?;
    let (owner, receipt) = (owner.clone(), receipt.map(str::to_owned));
    db.write(move |c| reserve(c, &key, &owner, receipt.as_deref(), receipt_key.as_deref()))
        .await
        .map_err(|e| e.to_string())
}

fn reserve(
    c: &mut rusqlite::Connection,
    key: &str,
    owner: &Owner,
    receipt: Option<&str>,
    receipt_key: Option<&str>,
) -> rusqlite::Result<bool> {
    let tx = c.transaction()?;
    let allowed = reserve_in(&tx, key, owner, receipt, receipt_key)?;
    tx.commit()?;
    Ok(allowed)
}

fn reserve_in(
    tx: &rusqlite::Transaction<'_>,
    key: &str,
    owner: &Owner,
    receipt: Option<&str>,
    receipt_key: Option<&str>,
) -> rusqlite::Result<bool> {
    let load = |kind: &str, id: &str| {
        tx.query_row(
            "SELECT body FROM core_state WHERE kind=?1 AND id=?2",
            params![kind, id],
            |r| r.get::<_, String>(0),
        )
        .optional()
    };
    let store = |kind: &str, id: &str, body: String| {
        tx.execute(
        "INSERT INTO core_state(kind,id,body,updated_at) VALUES (?1,?2,?3,?4) ON CONFLICT(kind,id) DO UPDATE SET body=excluded.body,updated_at=excluded.updated_at",
        params![kind,id,body,chrono::Utc::now().to_rfc3339()]
    )
    };
    let json = |e: serde_json::Error| rusqlite::Error::ToSqlConversionFailure(Box::new(e));
    let mut seen: Seen = load("cex_wire_observed", key)?
        .map(|s| serde_json::from_str(&s))
        .transpose()
        .map_err(json)?
        .unwrap_or_default();
    let withdrawal_key =
        serde_json::to_string(&(&owner.sender_account, &owner.withdrawal)).map_err(json)?;
    let withdrawal_bound = load("cex_withdrawal_claim", &withdrawal_key)?;
    let same = seen.receipts.iter().find(|(o, _)| o == owner);
    let allowed = if let (Some(id), Some(id_key)) = (receipt, receipt_key) {
        if seen.normal || same.is_some_and(|(_, old)| old != id) {
            return Ok(false);
        }
        let binding = serde_json::to_string(&(key, owner)).map_err(json)?;
        if load("cex_deposit_claim", id_key)?.is_some_and(|b| b != binding)
            || withdrawal_bound.as_deref().is_some_and(|b| b != id_key)
        {
            return Ok(false);
        }
        if same.is_none() {
            store("cex_deposit_claim", id_key, binding)?;
            store("cex_withdrawal_claim", &withdrawal_key, id_key.to_string())?;
            seen.receipts.push((owner.clone(), id.to_string()));
            store(
                "cex_wire_observed",
                key,
                serde_json::to_string(&seen).map_err(json)?,
            )?;
        }
        true
    } else if seen.receipts.is_empty() && withdrawal_bound.is_none() {
        if !seen.normal {
            seen.normal = true;
            store(
                "cex_wire_observed",
                key,
                serde_json::to_string(&seen).map_err(json)?,
            )?;
        }
        true
    } else {
        false
    };
    Ok(allowed)
}

/// Выбор и привязка в одной транзакции. Две ещё свободные строки неоднозначны.
/// Уже привязанная этой заявке запись воспроизводится при повторной сверке.
pub(super) async fn choose(
    db: &LedgerDb,
    network: &str,
    tx: &str,
    owner: &Owner,
    ids: Vec<String>,
) -> Result<Option<String>, String> {
    let key = serde_json::to_string(&("poloniex", network, crate::gateway::tx_hash::norm(tx)))
        .map_err(|e| e.to_string())?;
    let owner = owner.clone();
    db.write(move |c| select(c, &key, &owner, &ids))
        .await
        .map_err(|e| e.to_string())
}

fn select(
    c: &mut rusqlite::Connection,
    key: &str,
    owner: &Owner,
    ids: &[String],
) -> rusqlite::Result<Option<String>> {
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let json = |e| rusqlite::Error::ToSqlConversionFailure(Box::new(e));
    let binding = serde_json::to_string(&(key, owner)).map_err(json)?;
    let mut free = Vec::new();
    let mut mine = None;
    for id in ids {
        let k = serde_json::to_string(&("poloniex", id)).map_err(json)?;
        let bound: Option<String> = tx
            .query_row(
                "SELECT body FROM core_state WHERE kind='cex_deposit_claim' AND id=?1",
                [&k],
                |r| r.get(0),
            )
            .optional()?;
        match bound {
            Some(b) if b == binding => mine = Some((id, k)),
            None => free.push((id, k)),
            _ => {}
        }
    }
    let pair = mine.or_else(|| if free.len() == 1 { free.pop() } else { None });
    let Some((id, k)) = pair else { return Ok(None) };
    if !reserve_in(&tx, key, owner, Some(id), Some(&k))? {
        return Ok(None);
    }
    tx.commit()?;
    Ok(Some(id.clone()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn laptop_one_receipt_cannot_credit_two_legs_even_after_reopening_the_ledger() {
        let rows: serde_json::Value = serde_json::from_str(include_str!(
            "../../tests/data/return_credit_2026-11-30/laptop-journal.json"
        ))
        .unwrap();
        let entry = |id| {
            rows.as_array()
                .unwrap()
                .iter()
                .find(|r| r["id"] == serde_json::Value::from(id))
                .unwrap()["message"]
                .as_str()
                .unwrap()
        };
        let sender = entry(18638672_i64);
        let hash = sender.split_whitespace().last().unwrap();
        let own = Owner {
            sender_account: "account".into(),
            withdrawal: "first".into(),
            deal: sender.split_whitespace().next().unwrap().into(),
        };
        let other = Owner {
            withdrawal: "second".into(),
            deal: "concurrent".into(),
            ..own.clone()
        };
        assert!(entry(18623132).contains("+999.83608") && entry(18638692).contains("999.83608"));
        let file = std::env::temp_dir().join(format!(
            "arb-receipts-{}-{}.db",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let mut c = rusqlite::Connection::open(&file).unwrap();
        c.execute_batch("CREATE TABLE core_state(kind TEXT NOT NULL,id TEXT NOT NULL,body TEXT NOT NULL,updated_at TEXT NOT NULL,PRIMARY KEY(kind,id))").unwrap();
        let candidates = vec!["1".to_string(), "2".to_string()];
        assert_eq!(select(&mut c, hash, &own, &candidates).unwrap(), None);
        assert_eq!(
            select(&mut c, hash, &own, &candidates[..1])
                .unwrap()
                .as_deref(),
            Some("1")
        );
        drop(c);
        let mut c = rusqlite::Connection::open(&file).unwrap();
        assert_eq!(
            select(&mut c, hash, &own, &candidates).unwrap().as_deref(),
            Some("1")
        );
        assert!(!reserve(&mut c, hash, &other, None, None).unwrap());
        assert_eq!(
            select(&mut c, hash, &other, &candidates[..1]).unwrap(),
            None
        );
        assert!(!reserve(&mut c, "replaced-tx", &own, None, None).unwrap());
        assert_eq!(
            select(&mut c, hash, &other, &candidates)
                .unwrap()
                .as_deref(),
            Some("2")
        );

        // Если штатный путь уже пошёл по tx, позднее предложение раннего
        // зачисления другого вывода не может повторно использовать этот tx.
        let normal = Owner {
            withdrawal: "normal".into(),
            ..other.clone()
        };
        assert!(reserve(&mut c, "ordinary-tx", &normal, None, None).unwrap());
        assert!(!reserve(&mut c, "ordinary-tx", &other, Some("3"), Some("poloniex/3")).unwrap());
        drop(c);
        std::fs::remove_file(file).unwrap();
    }
}
