//! Файл: tests/thread_nice_668.rs
//! Что проверяет: решение 668 — пониженный приоритет потоков расчёта кругов (venues/bsc_dex/thread_nice.rs):
//! - nice 19 получает только вызвавший поток, остальные — прежний;
//! - поток, созданный из пониженного, тоже nice 19 — поэтому круги с ожиданием узла и вложенным счётом (spawn_blocking) идут в
//!   потоках с обычным приоритетом (quote/cycle_uni_spread.rs).
//!
//! Кто вызывает: cargo test (Linux). От чего зависит: arb::venues::bsc_dex::thread_nice.
#![cfg(target_os = "linux")]

use arb::venues::bsc_dex::thread_nice::lower;

/// nice вызывающего потока.
fn nice() -> i32 {
    // SAFETY: вызов libc без указателей; who 0 — вызывающий поток.
    unsafe { libc::getpriority(libc::PRIO_PROCESS, 0) }
}

#[test]
fn only_the_calling_thread_and_its_children_are_lowered() {
    let before = nice();
    let run = || {
        let got = lower();
        assert_eq!(got.policy, Some("nice 19"), "{:?}", got.why);
        (nice(), std::thread::spawn(nice).join().unwrap())
    };
    assert_eq!(std::thread::spawn(run).join().unwrap(), (19, 19));
    assert_eq!((nice(), std::thread::spawn(nice).join().unwrap()), (before, before));
}
