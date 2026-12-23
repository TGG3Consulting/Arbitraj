//! Файл: core/cand_cap.rs
//! Что делает: предел одновременных расчётов кандидатов (решения 88, 334; вынос из candidates.rs — решение 582) и счёт
//! расчётов для сторожа расчётов (core/calc_pulse.rs): начато / кончено. Правило R2 сторожа: идут расчёты, а за окно ни
//! один не кончился.
//! Кто вызывает: core/candidates.rs (cap, full, counted).
//! От чего зависит: core/engine.rs, core/cand_wait.rs (имя настройки), core/calc_pulse.rs (счётчики), settings.
//! Настройки: profit.calc_concurrency (0 или не задана — без предела).

use std::future::Future;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::settings::read::At;

use super::cand_wait;
use super::engine::Core;

/// profit.calc_concurrency (0 или не задана — без предела). Ошибок нет.
pub(super) fn cap(core: &Core) -> Option<usize> {
    core.inner
        .deps
        .settings
        .integer(cand_wait::CAP, At::default())
        .ok()
        .filter(|n| *n > 0)
        .map(|n| n as usize)
}

/// Предел одновременных расчётов достигнут. Принимает: ядро, счётчик идущих. Ошибок нет.
pub(super) fn full(core: &Core, inflight: &AtomicUsize) -> bool {
    cap(core).is_some_and(|c| inflight.load(Ordering::Acquire) >= c)
}

/// Расчёт кандидата со счётом «начат / кончен» (сторож расчётов). Принимает: расчёт. Возвращает: его итог. Ошибок нет.
pub(super) async fn counted<F: Future>(work: F) -> F::Output {
    super::calc_pulse::calc_begun();
    let out = work.await;
    super::calc_pulse::calc_done();
    out
}
