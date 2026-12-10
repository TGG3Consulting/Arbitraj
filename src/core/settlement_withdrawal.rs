//! Файл: core/settlement_withdrawal.rs.
//! Что делает: сверяет вывод по сохранённым реквизитам; однозначный отказ площадки на POST — в архив попыток (refused).
//! Кто вызывает: перевод расчётного токена.
//! От чего зависит: API шлюза и журнал идентификаторов.
//! Настройки: рынок и кошелёк задаются поручением.
use super::{
    settlement_effect::{commit, same, uncertain},
    settlement_market::Market,
    types::{CoinNetworkInfo, DexAccountId, Transfer, VenueId, WithdrawRequest},
};
use crate::{
    gateway::{
        contract::Venue,
        errors::{ErrorCode, GatewayError, GatewayResult},
        settlement_intent::{self as log, Entry, Outcome, Request},
    },
    storage::db::Db,
};
fn withdrawal_key(
    m: &Market,
    deal: &str,
    venue: &VenueId,
    to: &VenueId,
    account: Option<&DexAccountId>,
) -> GatewayResult<String> {
    serde_json::to_string(&("withdraw", deal, venue, to, account, m))
        .map_err(|e| uncertain(venue, e.to_string()))
}

/// Записанные до POST реквизиты нужны для сверки вывода даже после списания всего баланса.
pub async fn previous_withdrawal(
    db: &Db,
    m: &Market,
    deal: &str,
    venue: &VenueId,
    to: &VenueId,
    account: Option<&DexAccountId>,
) -> GatewayResult<Option<WithdrawRequest>> {
    let key = withdrawal_key(m, deal, venue, to, account)?;
    match log::load(db, &key).await.map_err(|e| uncertain(venue, e))? {
        None => Ok(None),
        Some(Entry {
            operation: Request::Withdrawal(req),
            ..
        }) => Ok(Some(*req)),
        Some(_) => Err(uncertain(venue, "Несовместимая запись вывода конверсии")),
    }
}

/// Один вывод расчётного актива. Успешный результат позволяет обычному наблюдателю продолжить отслеживание зачисления.
pub async fn withdraw(
    db: &Db,
    (m, token): (&Market, &crate::core::types::Asset),
    gateway: &dyn Venue,
    req: &WithdrawRequest,
    to: &VenueId,
    account: Option<&DexAccountId>,
    network: Option<&CoinNetworkInfo>,
) -> GatewayResult<Transfer> {
    let venue = gateway.id();
    if !gateway.supports_settlement_withdrawal()
        || req.venue != venue
        || req.asset != *token
        || req.asset.ticker != token.ticker
        || token.contract.is_none()
        || token.chain != m.asset.chain
    {
        return Err(GatewayError::new(
            ErrorCode::NotApplicable,
            Some(venue),
            "Площадка не сохраняет идентификатор вывода расчётного токена до отправки",
        ));
    }
    if venue == m.cex && req.network != m.cex_network {
        return Err(uncertain(
            &venue,
            "Имя сети вывода отличается от сохранённой сети биржи",
        ));
    }
    let old = serde_json::to_string(&("withdraw", &req.deal_id, &venue, to, account))
        .map_err(|e| uncertain(&venue, e.to_string()))?;
    if let Some(row) = log::load(db, &old)
        .await
        .map_err(|e| uncertain(&venue, e))?
    {
        return Err(uncertain(
            &venue,
            "У сделки есть вывод без сохранённого рынка; требуется сверка исходного ID",
        )
        .pending(row.lookup));
    }
    let key = withdrawal_key(m, &req.deal_id, &venue, to, account)?;
    let operation = Request::Withdrawal(Box::new(req.clone()));
    let result = match log::load(db, &key)
        .await
        .map_err(|e| uncertain(&venue, e))?
    {
        Some(Entry {
            operation: old,
            lookup,
            result,
            ..
        }) => {
            if !same(&old, &operation) {
                return Err(uncertain(
                    &venue,
                    "Реквизиты сохранённого вывода конверсии отличаются",
                ));
            }
            if let Some(Outcome::Withdrawal(r)) = result {
                return Ok(*r);
            }
            // Решение арбитра 29.11.2026: площадка нашла запись вывода по своему ID с окончательным отказом
            // (WithdrawRejected без «чем найти»: XT FAIL/CANCEL, Gate CANCEL/REJECT, Binance 3) — как отказ POST: запись
            // в архив попыток (refused), иначе ошибка повторялась на каждом проходе.
            let found = match gateway.resolve_withdraw(req.clone(), &lookup).await {
                Err(e) if e.code == ErrorCode::WithdrawRejected && e.pending.is_none() => {
                    refused(db, &key, &e, false).await;
                    return Err(e);
                }
                other => other?,
            };
            found.ok_or_else(|| {
                uncertain(
                    &venue,
                    "Вывод конверсии зарегистрирован, статус ещё не подтверждён",
                )
                .pending(lookup)
            })?
        }
        None => {
            let sent = log::scope(db, &key, operation, async {
                match network {
                    Some(info) => gateway.withdraw_with_network(req.clone(), info).await,
                    None => gateway.withdraw(req.clone()).await,
                }
            })
            .await;
            match sent {
                Ok(t) => t,
                Err(e) => {
                    refused(db, &key, &e, true).await;
                    return Err(e);
                }
            }
        }
    };
    match commit(db, &key, &venue, Outcome::Withdrawal(Box::new(result))).await? {
        Outcome::Withdrawal(done) => Ok(*done),
        _ => Err(uncertain(
            &venue,
            "Несовместимый вид сохранённого результата конверсии",
        )),
    }
}

/// Что делает: однозначный отказ площадки на POST вывода (вывод не создан — то же правило, что у повтора возврата USDT,
/// OpError::withdraw_unsent, решения 163/220: WithdrawRejected, InvalidAddress, AccountRestricted, WithdrawLimit,
/// WithdrawLocked, нехватка средств и отказы доступа) — запись шага, сохранённая адаптером до POST (before_send),
/// закрывается в архив попыток `ключ/closed/<свой ID>` с причиной. Без этого следующий проход видел запись без итога
/// и ждал «Вывод конверсии зарегистрирован, статус ещё не подтверждён» без конца (живой KOR 29.11.2026, Bybit 131002).
/// Исход неизвестен (OutcomeUnknown, есть факт транзакции) — запись остаётся для сверки. Принимает: базу, ключ шага,
/// ошибку POST, `post` — отказ на сам POST (решение 515: тогда в архив пишется и код ошибки, archive_unsent; найденный
/// по своему ID отказ — без кода). Ошибок нет: не закрылась (CAS) — запись остаётся, как раньше.
async fn refused(db: &Db, key: &str, e: &GatewayError, post: bool) {
    if e.pending.is_some() || !super::op_error::OpError::from(e).withdraw_unsent() {
        return;
    }
    if let Ok(Some(entry)) = log::load(db, key).await
        && entry.result.is_none()
    {
        let why = format!("Площадка отказала до создания вывода: {}", e.message);
        let _ = if post {
            log::archive_unsent(db, key, &entry, &why, e.code).await
        } else {
            log::archive_attempt(db, key, &entry, &why).await
        };
    }
}

/// Что делает: решение 515 — последняя закрытая попытка вывода шага (по времени закрытия, одна строка): её свой ID и
/// код отказа площадки на POST (`unsent_code`, archive_unsent; у отказа после принятия и у старых записей — None).
/// Текст причины не читается. Принимает: как previous_withdrawal. Возвращает: None — закрытых попыток нет.
/// Ошибки: SQLite, JSON ключа или записи.
pub async fn last_refusal(
    db: &Db,
    m: &Market,
    deal: &str,
    venue: &VenueId,
    to: &VenueId,
    account: Option<&DexAccountId>,
) -> GatewayResult<Option<(String, Option<ErrorCode>)>> {
    let prefix = format!("{}/closed/", withdrawal_key(m, deal, venue, to, account)?);
    let row = db
        .ledger()
        .read(move |c| {
            use rusqlite::OptionalExtension;
            c.query_row(
                "SELECT substr(id,length(?3)+1),json_extract(body,'$.unsent_code') FROM core_state
                 WHERE kind IN (?1,?2) AND substr(id,1,length(?3))=?3 ORDER BY updated_at DESC,rowid DESC LIMIT 1",
                rusqlite::params![log::KIND, log::LEGACY, prefix],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()
        })
        .await
        .map_err(|e| uncertain(venue, e.to_string()))?;
    let Some((attempt, code)) = row else {
        return Ok(None);
    };
    let code = match code {
        Some(c) => Some(
            serde_json::from_value(serde_json::Value::String(c))
                .map_err(|e| uncertain(venue, e.to_string()))?,
        ),
        None => None,
    };
    Ok(Some((attempt, code)))
}

/// Что делает: был ли по шагу вывода однозначный отказ площадки (запись в архиве попыток, refused). Принимает: как
/// previous_withdrawal. Возвращает: true — отказ записан. Ошибки: SQLite, JSON ключа.
pub async fn refused_withdrawal(
    db: &Db,
    m: &Market,
    deal: &str,
    venue: &VenueId,
    to: &VenueId,
    account: Option<&DexAccountId>,
) -> GatewayResult<bool> {
    let prefix = format!("{}/closed/", withdrawal_key(m, deal, venue, to, account)?);
    db.ledger()
        .read(move |c| {
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM core_state WHERE kind IN (?1,?2) AND substr(id,1,length(?3))=?3)",
                rusqlite::params![log::KIND, log::LEGACY, prefix],
                |r| r.get::<_, bool>(0),
            )
        })
        .await
        .map_err(|e| uncertain(venue, e.to_string()))
}

/// Что делает: площадка приняла вывод, а потом отказала (статус Rejected / Cancelled или WithdrawRejected в статусе —
/// деньги вернулись на счёт отправителя, решение 405, transfers.rs go): запись шага с принятым итогом закрывается в
/// архив попыток, как отказ до создания (refused) — дальше проход видит «живого вывода нет» (аудит 29.11.2026, Д2:
/// раньше восстановление повторяло тот же статус без конца). Принимает: как previous_withdrawal и причину.
/// Возвращает: причину для отказа прохода. Ошибок нет: не закрылась — в тексте.
pub async fn close_refused(
    db: &Db,
    (m, deal): (&Market, &str),
    (venue, to): (&VenueId, &VenueId),
    account: Option<&DexAccountId>,
    why: String,
) -> String {
    let Ok(key) = withdrawal_key(m, deal, venue, to, account) else {
        return why;
    };
    match log::load(db, &key).await {
        Ok(Some(entry)) => match log::archive_attempt(db, &key, &entry, &why).await {
            Ok(()) => why,
            Err(e) => format!("{why}; запись вывода не закрыта: {e}"),
        },
        _ => why,
    }
}
