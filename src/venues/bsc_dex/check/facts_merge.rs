//! Файл: venues/bsc_dex/check/facts_merge.rs
//! Что делает: решение 631 — какая строка факта остаётся на диске, когда её пишут двое: рынок и вселенная площадки (общие виды
//! pool_facts и token_gas, storage/venue_state.rs merge_many — сверка и запись одной транзакцией):
//! - pool: та же монета пула — побеждает более новое время замера; монета другая (пул был у вселенной, стал рыночным или
//!   наоборот) — строка рынка главнее: вселенная заменяет её только после срока check.facts_max_age_s, рынок заменяет всегда.
//!   Строка без монеты (записана до решения 631) — рыночная;
//! - gas: газ перевода токена — более новое время замера;
//! - битая строка, другой номер формата или время замера из будущего (часы сервера перевели назад) — заменяется.
//!
//! Кто вызывает: check/facts_writer.rs (save), тесты.
//! От чего зависит: check/facts_disk.rs. Настройки: нет (срок передаёт писатель).

use chrono::{Duration, Utc};

use super::facts_disk::{FORMAT, Fact, TokenGas};

/// Заменяет ли новая строка факта пула старую (см. шапку). Принимает: пишет ли рынок, срок факта (с), строки. Ошибок нет.
pub fn pool(market: bool, age_s: u64, old: &str, new: &str) -> bool {
    let (Ok(o), Ok(n)) = (serde_json::from_str::<Fact>(old), serde_json::from_str::<Fact>(new)) else { return true };
    if o.v != FORMAT || o.at > Utc::now() {
        return true;
    }
    if o.id.coin == n.id.coin || (market && o.id.coin.is_none()) {
        return n.at >= o.at;
    }
    market || o.at + Duration::seconds(age_s as i64) <= Utc::now()
}

/// То же для газа перевода токена. Ошибок нет.
pub fn gas(old: &str, new: &str) -> bool {
    match (serde_json::from_str::<TokenGas>(old), serde_json::from_str::<TokenGas>(new)) {
        (Ok(o), Ok(n)) if o.v == FORMAT && o.at <= Utc::now() => n.at >= o.at,
        _ => true,
    }
}
