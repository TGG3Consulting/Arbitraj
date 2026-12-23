//! Файл: core/cycle_pulse.rs
//! Что делает: решение 582 (часть E, Б4) — счётчики прохода DEX ↔ DEX по площадке для сторожа расчётов
//! (core/calc_pulse.rs): толчков принято, поисков циклов начато и кончено, и сколько идёт текущий поиск
//! (Venue::dex_cycles → venues/bsc_dex/venue_scan.rs: место счёта яруса Background и очередь узла — ожидания без срока).
//! Поиск дольше окна сторожа — правило R3 (тревога и пинок ожиданий). Отмены нет: проход снимает метки изменений до
//! await (решение 582 §5.2) — брошенный поиск их потерял бы. Счётчики — статик процесса (одно ядро на процесс,
//! площадки по id). Здесь же — цикл проходов площадки (вынос из cycle_watch.rs: толчок → проход → пауза
//! dex_dex.scan_min_interval_ms), он считает толчки.
//! Кто вызывает: core/cycle_watch.rs (passes, scan), core/calc_pulse.rs (snapshot).
//! От чего зависит: core/types (VenueId), tokio (Notify, время).
//! Настройки: нет своих (пауза между проходами — у прохода cycle_watch.rs).

use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{LazyLock, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::core::types::VenueId;

/// Снимок площадки: толчков, поисков начато и кончено, сколько идёт текущий поиск (мс; None — не идёт).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CycleSnap {
    pub pushed: u64,
    pub begun: u64,
    pub done: u64,
    pub running_ms: Option<u64>,
}

/// Счётчики площадки и начало текущего поиска.
#[derive(Default)]
struct Lane {
    pushed: u64,
    begun: u64,
    done: u64,
    since: Option<Instant>,
}

static LANES: LazyLock<Mutex<BTreeMap<String, Lane>>> = LazyLock::new(Default::default);

/// Замок счётчиков (отравленный — как есть). Ошибок нет.
fn lanes() -> MutexGuard<'static, BTreeMap<String, Lane>> {
    LANES.lock().unwrap_or_else(|p| p.into_inner())
}

/// Конец поиска при любом исходе (страж).
struct Scan(String);

impl Drop for Scan {
    fn drop(&mut self) {
        let mut m = lanes();
        let l = m.entry(self.0.clone()).or_default();
        l.done += 1;
        l.since = None;
    }
}

/// Поиск циклов площадки со счётом «начат / кончен». Принимает: площадку, поиск. Возвращает: его итог. Ошибок нет.
pub async fn scan<F: Future>(v: &VenueId, work: F) -> F::Output {
    {
        let mut m = lanes();
        let l = m.entry(v.0.clone()).or_default();
        l.begun += 1;
        l.since = Some(Instant::now());
    }
    let _end = Scan(v.0.clone());
    work.await
}

/// Снимок всех площадок по id. Ошибок нет.
pub fn snapshot() -> Vec<(String, CycleSnap)> {
    let now = Instant::now();
    lanes()
        .iter()
        .map(|(k, l)| {
            let running_ms = l.since.map(|s| now.saturating_duration_since(s).as_millis() as u64);
            (k.clone(), CycleSnap { pushed: l.pushed, begun: l.begun, done: l.done, running_ms })
        })
        .collect()
}

/// Цикл проходов площадки (вынос из cycle_watch.rs): ждёт толчка (толчки во время прохода сливаются в один повтор —
/// Notify), считает толчок, проход, затем пауза до прошлого начала + промежуток, который вернул проход. Принимает:
/// площадку, толчок, проход. Не кончается. Ошибок нет.
pub async fn passes<F: Future<Output = Option<Duration>>>(
    v: &VenueId,
    wake: &tokio::sync::Notify,
    mut pass: impl FnMut() -> F,
) {
    loop {
        wake.notified().await;
        lanes().entry(v.0.clone()).or_default().pushed += 1;
        let started = Instant::now();
        if let Some(left) = pass()
            .await
            .and_then(|gap| gap.checked_sub(started.elapsed()))
        {
            tokio::time::sleep(left).await;
        }
    }
}
