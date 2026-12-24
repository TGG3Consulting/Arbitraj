//! Файл: venues/bsc_dex/check/router_scan_tests.rs
//! Что делает: решение 625 (К31) — какие пары спрашивает фоновый поиск: образец один на DEX, после отказа — каждая пара, пара с
//! признаком — раз в интервал и после смены роутера или его кода.
//! Кто вызывает: cargo test. От чего зависит: check/router_scan.rs (due). Моков нет.

use super::due;

/// Условия решения 625: образец один; отказ — все; признак — по интервалу и после смены роутера.
#[test]
fn one_sample_then_all_pairs_of_a_refusing_dex() {
    assert!(due(false, true, false, (false, false)), "образец");
    assert!(
        !due(false, true, true, (false, true)),
        "образец прошёл — остальные не спрашиваются"
    );
    assert!(
        due(false, true, false, (true, true)),
        "отказ — проверяется каждая пара"
    );
    assert!(
        !due(false, false, true, (true, false)),
        "проверенная без признака — один раз"
    );
    assert!(due(true, false, true, (true, false)) && due(true, true, false, (true, false)));
    assert!(
        !due(true, false, false, (true, false)),
        "между проходами признак не перепроверяется"
    );
}
