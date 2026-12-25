//! Файл: core/cycle_pause.rs
//! Что делает: решение 567 (К4, С10) — пауза ОДНОГО цикла после отката в блоке (S8b автомата, design 5.1): ключ цикла
//! (канонический, cycle_state::key) → до какого времени. Срок — signal.route_cooldown_s. Ставится после отката цикла
//! любого режима в блоке (638-2) и после невхода круга обоих режимов в любом канале (решения 627, 638-3, 641; core/cycle_errors.rs), читается в cycle_watch::pass перед планом: ключ на паузе — причина
//! «цикл на паузе после отката или невхода», следующий кандидат. Площадка DEX и другие циклы не останавливаются (не route_pause.rs:
//! тот ставит паузу Direction для Signals, которые циклы не читают — critique-1, К4). Только в памяти (после перезапуска
//! паузы нет — как у паузы направления).
//! Кто вызывает: core/cycle_errors.rs (put, miss, landed), core/cycle_watch.rs (left).
//! От чего зависит: engine.rs (Core), settings.
//! Настройки: send.private_miss_max, send.private_miss_pause_s [площадка DEX] (miss); signal.route_cooldown_s (не задана — паузы нет, запись Warn в журнал core.cycle один раз на смену).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use crate::core::types::VenueId;
use crate::settings::read::At;

use super::engine::{Core, lk};

/// Память пауз циклов: ключ → момент снятия; решение 627 — ключ → невходов круга подряд.
#[derive(Default)]
pub struct Pauses(Mutex<HashMap<String, Instant>>, Mutex<HashMap<String, u64>>);

/// Что делает: ставит паузу циклу на signal.route_cooldown_s. Принимает: ядро, ключ цикла. Возвращает: срок паузы или
/// None — настройка не задана/неверна (паузы нет). Ошибок нет.
pub fn put(core: &Core, key: &str) -> Option<Duration> {
    let s = core
        .inner
        .deps
        .settings
        .circle()
        .integer("signal.route_cooldown_s", At::default());
    let d = Duration::from_secs(s.ok().filter(|s| *s > 0)?);
    let mut m = lk(&core.inner.cycles.pauses.0);
    let now = Instant::now();
    m.retain(|_, until| *until > now);
    m.insert(key.to_string(), now + d);
    Some(d)
}

/// Что делает: решения 627 (К13), 641 — круг не вошёл в блок, канал любой: пауза signal.route_cooldown_s, как после отката; на
/// send.private_miss_max-м невходе подряд — большее из неё и send.private_miss_pause_s, счёт с нуля. Не заданы обе — только
/// первая. Принимает: ядро, площадку, ключ. Ошибок нет.
pub fn miss(core: &Core, v: &VenueId, key: &str) {
    let base = put(core, key).unwrap_or_default();
    let s = core.inner.deps.settings.circle(); // решение 667: сначала пара «DEX ↔ DEX»
    let int = |name| s.integer(name, At { venue: Some(&v.0), coin: None }).ok();
    let (Some(max), Some(pause)) = (int("send.private_miss_max"), int("send.private_miss_pause_s")) else {
        return;
    };
    let mut counts = lk(&core.inner.cycles.pauses.1);
    let n = counts.entry(key.to_string()).or_default();
    *n += 1;
    if *n < max {
        return;
    }
    counts.remove(key);
    drop(counts);
    let until = Instant::now() + base.max(Duration::from_secs(pause));
    lk(&core.inner.cycles.pauses.0).insert(key.to_string(), until);
}

/// Что делает: круг попал в блок (исполнен или откатился) — невходы подряд с нуля. Принимает: ядро, ключ. Ошибок нет.
pub fn landed(core: &Core, key: &str) {
    lk(&core.inner.cycles.pauses.1).remove(key);
}

/// Что делает: сколько ещё стоит пауза цикла. Принимает: ядро, ключ. Возвращает: остаток или None — паузы нет. Ошибок нет.
pub fn left(core: &Core, key: &str) -> Option<Duration> {
    let m = lk(&core.inner.cycles.pauses.0);
    m.get(key)
        .and_then(|until| until.checked_duration_since(Instant::now()))
}

/// Причина отказа цикла на паузе (журнал core.cycle — один раз на смену причины, поэтому без остатка секунд).
pub const REASON: &str = "цикл на паузе после отката или невхода (signal.route_cooldown_s, send.private_miss_pause_s)";
