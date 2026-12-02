//! Устойчивый итог ручной конверсии отдельной части. Соседний возврат сохраняет всю
//! карточку сделки, поэтому номер IOC и зачтённая сумма имеют собственный ключ SQLite.
use super::{
    deal::Deal,
    engine::{Core, lk},
    settlement_convert_part::{PartMiss, put},
    types::VenueId,
    usdt_return_parts,
    usdt_return_state::UsdtReturn,
};
use crate::storage::db::Db;
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

const KIND: &str = "settlement_manual_part";

#[derive(Serialize, Deserialize, Clone)]
pub(super) struct Row {
    pub deal: String,
    pub at: VenueId,
    pub pm: PartMiss,
    pub state: UsdtReturn,
}

impl Row {
    pub fn apply(&self, d: &mut Deal) {
        put(d, &self.at, (!self.state.finished()).then_some(&self.pm));
        usdt_return_parts::put(d, self.state.clone());
    }
}

/// Пока идёт ручная команда, ни одна вторая кнопка этой же части не может взять устаревший снимок сделки.
static BUSY: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);
pub(super) struct Claim(String);
impl Drop for Claim {
    fn drop(&mut self) {
        lk(&BUSY).remove(&self.0);
    }
}
fn key(deal: &str, at: &VenueId) -> String {
    format!("{deal}@{}", at.0)
}
pub(super) fn claim(deal: &str, at: &VenueId) -> Result<Claim, String> {
    let key = key(deal, at);
    if lk(&BUSY).insert(key.clone()) {
        Ok(Claim(key))
    } else {
        Err("Возврат этой части уже разбирается".into())
    }
}

pub(super) async fn get(db: &Db, deal: &str, at: &VenueId) -> Result<Option<Row>, String> {
    let key = key(deal, at);
    let raw = db
        .ledger()
        .read(move |c| {
            c.query_row(
                "SELECT body FROM core_state WHERE kind=?1 AND id=?2",
                params![KIND, key],
                |r| r.get::<_, String>(0),
            )
            .optional()
        })
        .await
        .map_err(|e| e.to_string())?;
    raw.map(|s| decode(deal, at, &s)).transpose()
}

fn decode(deal: &str, at: &VenueId, raw: &str) -> Result<Row, String> {
    let row: Row = serde_json::from_str(raw)
        .map_err(|e| format!("Повреждена запись ручного возврата {deal}@{}: {e}", at.0))?;
    if row.deal != deal
        || row.at != *at
        || row.state.venue() != at
        || row.pm.market.dex != *at
        || row.pm.to != row.pm.market.cex
        || row.pm.miss.applied_n > row.pm.miss.market_n
    {
        return Err(format!(
            "Реквизиты записи ручного возврата {deal}@{} не совпадают с ключом",
            at.0
        ));
    }
    Ok(row)
}

pub(super) struct Saved {
    pub deal: String,
    pub at: VenueId,
    pub value: Result<Row, String>,
}

pub(super) async fn all(db: &Db) -> Result<Vec<Saved>, String> {
    let bodies = db
        .ledger()
        .read(|c| {
            let mut st = c.prepare("SELECT id,body FROM core_state WHERE kind=?1")?;
            st.query_map([KIND], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()
        })
        .await
        .map_err(|e| e.to_string())?;
    let mut parts = Vec::new();
    for (key, raw) in bodies {
        let (id, venue) = key.rsplit_once('@').unwrap_or((&key, ""));
        let at = VenueId(venue.into());
        let value = decode(id, &at, &raw);
        parts.push(Saved {
            deal: id.to_string(),
            at,
            value,
        });
    }
    Ok(parts)
}

pub(super) async fn apply_saved(core: &Core, deals: &mut [Deal]) {
    use crate::storage::journal::Level;
    let deps = &core.inner.deps;
    let rows = match all(&deps.db).await {
        Ok(rows) if rows.is_empty() => return,
        Ok(rows) => rows,
        Err(e) => {
            deps.log(Level::Error,"core.ledger",None,format!("Не прочитан учёт ручных конверсий: {e}. Каждый возврат сверяет свою запись перед следующей отправкой"),None).await;
            return;
        }
    };
    let mut by_id: std::collections::HashMap<_, _> =
        deals.iter_mut().map(|d| (d.id.clone(), d)).collect();
    for r in rows {
        match r.value {
            Ok(row) => {
                if let Some(d) = by_id.get_mut(&r.deal) {
                    row.apply(d);
                }
            }
            Err(e) => {
                if let Some(d) = by_id.get_mut(&r.deal)
                    && let Some(part) = usdt_return_parts::get(d, Some(&r.at))
                {
                    let amount = match part {
                        UsdtReturn::NotReturned { amount, .. }
                        | UsdtReturn::Done { amount, .. }
                        | UsdtReturn::Pending { amount, .. }
                        | UsdtReturn::Manual { amount, .. }
                        | UsdtReturn::Retrying { amount, .. } => *amount,
                    };
                    usdt_return_parts::put(
                        d,
                        UsdtReturn::NotReturned {
                            at: r.at.clone(),
                            amount,
                            result_at_failure: None,
                            why: e.clone(),
                        },
                    );
                }
                deps.log(
                    Level::Error,
                    "core.settlement_storage",
                    Some(&r.at.0),
                    e,
                    None,
                )
                .await;
            }
        }
    }
}
/// Сохраняется только своя часть. Терминальный результат необратим, номера попытки и её применения не уменьшаются.
pub(super) async fn save(core: &Core, row: &Row) -> Result<(), String> {
    let key = key(&row.deal, &row.at);
    let body = serde_json::to_string(row).map_err(|e| e.to_string())?;
    let n = core.inner.deps.db.ledger().write(move |c| c.execute(
        "INSERT INTO core_state(kind,id,body,updated_at) VALUES (?1,?2,?3,?4)
         ON CONFLICT(kind,id) DO UPDATE SET body=excluded.body, updated_at=excluded.updated_at
         WHERE json_extract(core_state.body,'$.state.state')='not_returned'
         AND json_extract(core_state.body,'$.pm.path')=json_extract(excluded.body,'$.pm.path')
         AND json_extract(core_state.body,'$.pm.miss.market_n')<=json_extract(excluded.body,'$.pm.miss.market_n')
         AND json_extract(core_state.body,'$.pm.miss.applied_n')<=json_extract(excluded.body,'$.pm.miss.applied_n')",
         params![KIND,key,body,chrono::Utc::now().to_rfc3339()]
    )).await.map_err(|e| e.to_string())?;
    if n == 1 {
        Ok(())
    } else {
        Err(
            "Состояние ручной конверсии уже изменилось; требуется повторное чтение результата"
                .into(),
        )
    }
}
