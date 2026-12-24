//! Файл: venues/bsc_dex/check/router_scan_tests.rs
//! Что делает: решение 625 (К31) — правила фонового поиска: образец один на DEX, после закрытой пары — каждая, пара с признаком — раз
//! в интервал и после смены роутера или его кода; откат обоих путей ничего не запускает; сбой узла — пауза своей DEX, пара со сбоем
//! последней, смена роутера паузу снимает.
//! Кто вызывает: cargo test. От чего зависит: check/router_scan_book.rs. Моков нет.

use std::time::Duration;

use super::*;

fn pool(n: u8) -> PoolRef {
    PoolRef::Contract(Address::repeat_byte(n))
}

#[test]
fn one_sample_then_all_pairs_of_a_closed_dex() {
    let (a, b) = (pool(1), pool(2));
    let mut d = Dex::default();
    d.on(Address::repeat_byte(9), B256::ZERO);
    assert!(d.due(false, &a, false), "образец");
    // Откатились оба пути: пара проверена, DEX закрытой не считается — образцом идёт следующая, и на ней всё кончается.
    d.seen.insert(a.clone());
    assert!(d.due(false, &b, false));
    d.passed = true;
    assert!(!d.due(false, &b, true), "образец прошёл — остальные не спрашиваются");
    d.closed = true;
    assert!(d.due(false, &b, false) && !d.due(false, &a, true), "закрытая пара — каждая новая, один раз");
    assert!(d.due(true, &a, true) && !d.due(true, &a, false), "с признаком — раз в интервал");
    d.on(Address::repeat_byte(9), B256::repeat_byte(1));
    assert!(d.due(true, &a, false) && !d.closed && !d.passed, "код роутера сменился — заново");
}

#[test]
fn a_node_failure_holds_only_its_dex_and_the_pair_goes_last() {
    let (router, now) = (Address::repeat_byte(9), Instant::now());
    let later = now + Duration::from_secs(5);
    let mut d = Dex::default();
    d.hold(router, true, Some(later));
    assert!(d.held(router, now) && !d.held(router, later) && d.again() == Some(later));
    assert!(!d.held(Address::repeat_byte(8), now), "другой роутер — без паузы");
    d.hold(router, true, None);
    assert!(d.held(router, later) && d.again().is_none(), "пауза не задана — до полного прохода");
    d.hold(router, false, Some(later));
    assert!(!d.held(router, now));
    d.failed.insert(pool(1));
    let mut order = [(false, 1), (true, 2), (false, 3)];
    order.sort_by_key(|(marked, n)| d.rank(*marked, &pool(*n)));
    assert_eq!(order.map(|x| x.1), [2, 3, 1]);
}
