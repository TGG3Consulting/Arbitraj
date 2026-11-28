//! Файл: venues/bsc_dex/pools/why_once.rs
//! Что делает: причина отказа чтения на горячем пути (чтение пула на каждом блоке) — в журнал один раз на смену
//! причины: тот же текст у той же площадки, DEX и места повторно не пишется, новый текст (или прежний после успеха) —
//! пишется. Отказ не молчит и журнал не засоряется.
//! Кто вызывает: pools/antfarm_capacity.rs (available, observed).
//! От чего зависит: ctx.rs (log, place), storage/journal (Level).
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use crate::storage::journal::Level;

use super::super::ctx::Ctx;

/// Ключ: площадка, DEX, место отказа.
type Key = (&'static str, &'static str, &'static str);

/// Последняя записанная причина по ключу.
static LAST: LazyLock<Mutex<HashMap<Key, String>>> = LazyLock::new(Mutex::default);

/// Что делает: пишет причину в журнал (Warn, «dex.pool»), если по ключу она новая.
/// Принимает: окружение, id DEX, место отказа (короткая метка), текст причины. Ошибок нет.
pub async fn warn(ctx: &Ctx, dex: &'static str, place: &'static str, why: String) {
    let fresh = {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let key = (ctx.place.id, dex, place);
        last.insert(key, why.clone()).as_deref() != Some(why.as_str())
    };
    if fresh {
        let msg = format!("{dex}: {place} — {why}");
        ctx.log(Level::Warn, "dex.pool", msg, None).await;
    }
}

/// Что делает: отказа по ключу больше нет — следующий отказ с тем же текстом снова попадёт в журнал.
/// Принимает: окружение, id DEX, место. Ошибок нет.
pub fn clear(ctx: &Ctx, dex: &'static str, place: &'static str) {
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    last.remove(&(ctx.place.id, dex, place));
}
