//! Файл: core/cycle_pause.rs
//! Что делает: решение 567 (К4, С10) — пауза ОДНОГО цикла после отката в блоке (S8b автомата, design 5.1): ключ цикла
//! (канонический, cycle_state::key) → до какого времени. Срок — signal.route_cooldown_s. Ставится после отката цикла
//! режима займа в блоке (core/cycle_errors.rs), читается в cycle_watch::pass перед планом: ключ на паузе — причина
//! «цикл на паузе после отката», следующий кандидат. Площадка DEX и другие циклы не останавливаются (не route_pause.rs:
//! тот ставит паузу Direction для Signals, которые циклы не читают — critique-1, К4). Только в памяти (после перезапуска
//! паузы нет — как у паузы направления).
//! Кто вызывает: core/cycle_errors.rs (put), core/cycle_watch.rs (left).
//! От чего зависит: engine.rs (Core), settings.
//! Настройки: signal.route_cooldown_s (не задана — паузы нет, запись Warn в журнал core.cycle один раз на смену).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::settings::read::At;

use super::engine::Core;

/// Память пауз циклов: ключ → момент снятия.
#[derive(Default)]
pub struct Pauses(Mutex<HashMap<String, Instant>>);

/// Что делает: ставит паузу циклу на signal.route_cooldown_s. Принимает: ядро, ключ цикла. Возвращает: срок паузы или
/// None — настройка не задана/неверна (паузы нет). Ошибок нет.
pub fn put(core: &Core, key: &str) -> Option<Duration> {
    let s = core
        .inner
        .deps
        .settings
        .integer("signal.route_cooldown_s", At::default());
    let d = Duration::from_secs(s.ok().filter(|s| *s > 0)?);
    let mut m = core
        .inner
        .cycles
        .pauses
        .0
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    let now = Instant::now();
    m.retain(|_, until| *until > now);
    m.insert(key.to_string(), now + d);
    Some(d)
}

/// Что делает: сколько ещё стоит пауза цикла. Принимает: ядро, ключ. Возвращает: остаток или None — паузы нет. Ошибок нет.
pub fn left(core: &Core, key: &str) -> Option<Duration> {
    let m = core
        .inner
        .cycles
        .pauses
        .0
        .lock()
        .unwrap_or_else(|p| p.into_inner());
    m.get(key)
        .and_then(|until| until.checked_duration_since(Instant::now()))
}

/// Причина отказа цикла на паузе (журнал core.cycle — один раз на смену причины, поэтому без остатка секунд).
pub const REASON: &str = "цикл на паузе после отката (signal.route_cooldown_s)";
