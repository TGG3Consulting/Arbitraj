//! Файл: venues/bsc_dex/pools/pool_note.rs
//! Что делает: решение 581 (Б1, доделка) — причины пула, которые видны на экране «Монеты» строкой подробностей, пока
//! действуют, хотя запись пула их не хранит: «формула не помещается в пачку» (FIT, pools/order_fit.rs) и «обмен на
//! площадке остановлен» (HALT, pools/ambient_levels.rs), «пара принимает обмен только от своего роутера» (router_only.rs, решение
//! 625), «проба пула не прошла» (check/probe_note.rs, решение 687). Ядро и расчёты их не читают.
//! Кто вызывает: pools/order_fit.rs, pools/order_read.rs, pools/ambient_levels.rs, check/probe_note.rs; pools/depth_facts.rs (list).
//! От чего зависит: ctx.rs (площадка), core/types (PoolRef).
//! Настройки: нет.

use std::collections::{BTreeMap, HashMap};
use std::sync::{LazyLock, Mutex, MutexGuard};

use crate::core::types::PoolRef;

use super::super::ctx::Ctx;

/// Формула перед сделкой не помещается в пачку лесенки.
pub const FIT: &str = "fit";
/// Обмен на площадке остановлен её владельцем.
pub const HALT: &str = "halt";

/// Причина и метка состояния, при котором она посчитана (у LLAMMA — active_band).
type Note = (i64, String);
type Notes = HashMap<(&'static str, PoolRef), BTreeMap<&'static str, Note>>;
static BOOK: LazyLock<Mutex<Notes>> = LazyLock::new(Mutex::default);

/// Короткий замок книги. Ошибок нет.
fn book() -> MutexGuard<'static, Notes> {
    BOOK.lock().unwrap_or_else(|p| p.into_inner())
}

/// Ставит причину `text` вида `kind` с меткой `mark`. Возвращает: true — причины этого вида у пула не было. Ошибок нет.
pub fn set(ctx: &Ctx, r: &PoolRef, kind: &'static str, mark: i64, text: String) -> bool {
    book().entry((ctx.place.id, r.clone())).or_default().insert(kind, (mark, text)).is_none()
}

/// Снимает причину вида `kind`. Ошибок нет.
pub fn clear(ctx: &Ctx, r: &PoolRef, kind: &'static str) {
    let mut b = book();
    let key = (ctx.place.id, r.clone());
    if let Some(m) = b.get_mut(&key) {
        m.remove(kind);
        if m.is_empty() {
            b.remove(&key);
        }
    }
}

/// Метка и причина вида `kind`. None — нет. Ошибок нет.
pub fn get(ctx: &Ctx, r: &PoolRef, kind: &'static str) -> Option<Note> {
    book().get(&(ctx.place.id, r.clone()))?.get(kind).cloned()
}

/// Все причины пула — для экрана. Ошибок нет.
pub fn list(ctx: &Ctx, r: &PoolRef) -> Vec<String> {
    book().get(&(ctx.place.id, r.clone())).map(|m| m.values().map(|n| n.1.clone()).collect()).unwrap_or_default()
}
