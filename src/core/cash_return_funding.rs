//! Файл: core/usdt_return_funding.rs
//! Что делает: решение 518 (Б2) — роль прежнего учёта «наше на main KuCoin» (kind kucoin_return_funding) перешла к
//! книге денег сделки (gateway/fund_book.rs). Здесь осталось только чтение старых строк при старте: Ready(receipt) —
//! деньги части на счёте вывода (OnWithdrawAcc), InFlight — вывод мог уйти (Unknown, ждёт сверки или человека).
//! Строки kucoin_return_funding не изменяются и новых не пишется; запись книги того же ключа важнее старой.
//! Кто вызывает: core/fund_book_flush.rs (start).
//! От чего зависит: storage/db.rs (ledger), gateway/fund_book.rs, serde_json.
//! Настройки: нет.

use rusqlite::params;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::gateway::fund_book::{self, Key, Step};
use crate::storage::db::Db;

/// Вид старых строк в core_state.
pub const KIND: &str = "kucoin_return_funding";

#[derive(Clone, Deserialize, Serialize)]
pub(super) struct Receipt {
    pub(super) amount: Decimal,
    pub(super) order_id: String,
}

#[derive(Deserialize, Serialize)]
pub(super) enum Stage {
    Ready(Receipt),
    InFlight(Option<Receipt>),
}

/// Шаг книги для старой строки. Принимает: стадию. Возвращает: шаг. Ошибок нет.
pub(super) fn step_of(stage: Stage) -> Step {
    let on = |r: Receipt| Step::OnWithdrawAcc { amount: r.amount, op_id: r.order_id, at: 0 };
    match stage {
        Stage::Ready(r) => on(r),
        Stage::InFlight(r) => Step::Unknown {
            last: Box::new(r.map_or(Step::Done, on)),
            why: "вывод мог уйти (старая запись kucoin_return_funding)".into(),
        },
    }
}

/// Ключ книги старой строки: владелец — сделка, биржа KuCoin, монета USDT (прежний учёт вёл только их).
pub(super) fn key_of(owner: &str) -> Key {
    Key { relay: owner.to_string(), venue: "kucoin".into(), ticker: "USDT".into() }
}

/// Импорт старых строк в книгу (только там, где записи книги нет). Принимает: базу.
/// Возвращает: ключи импортированных записей. Ошибки: база, JSON строки (битый JSON — ошибка: тихо не пропускаем).
pub async fn import_legacy(db: &Db) -> Result<Vec<Key>, String> {
    let rows = db
        .ledger()
        .read(|c| {
            let mut st = c.prepare("SELECT id, body FROM core_state WHERE kind = ?1")?;
            let it = st.query_map(params![KIND], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
            it.collect::<Result<Vec<_>, _>>()
        })
        .await
        .map_err(|e| format!("kucoin_return_funding: {e}"))?;
    let mut keys = Vec::new();
    for (owner, body) in rows {
        let stage: Stage = serde_json::from_str(&body).map_err(|e| format!("kucoin_return_funding {owner}: {e}"))?;
        let step = step_of(stage);
        let key = key_of(&owner);
        if fund_book::set(&key, |cur| cur.is_none().then(|| step.clone()))?.is_some() {
            keys.push(key);
        }
    }
    Ok(keys)
}
