//! Файл: tests/universe_rate_term_640.rs
//! Что делает: решение 640-б — срок пропавшего пула курса и отметка «всё заново»:
//! - пулов курса два, самый глубокий пропал насовсем, срок dex_dex.rate_lost_s вышел: пока курс в пределах шага, мелкий обмен во втором нового
//!   срока не даёт; ушёл дальше — новая запись без копии пропавшего;
//! - срок вышел, пока сверяли курс другой монеты, — он не потерян;
//! - первое наполнение снимает отметку «всё заново»: следующий мелкий обмен — один пул; наполнение не записано — отметка остаётся.
//!
//! Пары — запись r11; второй пул курса — условная копия.
//! Кто вызывает: cargo test. От чего зависит: tests/universe_rate_common, arb::venues::bsc_dex::pools.

mod route_common;
mod universe_rate_common;

use std::time::{Duration, Instant};

use serde_json::json;

use arb::core::types::PoolRef;
use arb::venues::bsc_dex::pools::{rate_held, rate_turn};
use universe_rate_common::{Scene, USDT, WETH, WETH_USDT, copy, scene, set, swap};

/// Сцена с двумя пулами курса WETH, срок — секунда. Возвращает: сцену и второй пул.
async fn two() -> (Scene, PoolRef) {
    let s = scene(true).await;
    set(&s.p, rate_held::LOST, json!(1)).await;
    let twin = copy(&s.u.reg.get(&WETH_USDT).unwrap(), 7, (9, 10));
    let r = twin.pool.reference.clone();
    s.u.reg.put(twin);
    (s, r)
}

/// С какого момента пропал записанный пул курса WETH. None — отметки нет.
fn since(s: &Scene) -> Option<Instant> {
    s.u.reg.depth().held().table().record(USDT, WETH).unwrap().lost.get(&WETH_USDT).copied()
}

#[tokio::test]
async fn a_pool_gone_for_good_gets_no_second_term() {
    let (s, second) = two().await;
    let held = s.u.reg.depth().held().clone();
    let mut w = s.start();
    let first = s.generation(WETH);
    s.u.reg.update(&WETH_USDT, |e| e.valid = false).unwrap();
    s.round(&mut w);
    let gone = since(&s).expect("пул пропал");
    assert_eq!(held.due(), Some(gone + Duration::from_secs(1)));

    tokio::time::sleep(Duration::from_millis(1100)).await;
    for _ in 0..2 {
        swap(&s.u.reg, &second, 1);
        assert_eq!(s.round(&mut w).evaluated.len(), 1);
        assert_eq!((s.generation(WETH), since(&s)), (first, Some(gone)), "срок прежний");
        assert_eq!(held.due(), None, "владельца будить незачем");
    }

    swap(&s.u.reg, &second, 200);
    s.round(&mut w);
    assert!(s.generation(WETH) > first);
    let t = held.table();
    let refs: Vec<_> = t.record(USDT, WETH).unwrap().pools().map(|e| e.pool.reference.clone()).collect();
    assert_eq!(refs, [second], "копия пропавшего в новой записи");
    assert_eq!(since(&s), None);
}

#[tokio::test]
async fn a_term_that_ends_during_another_check_is_not_lost() {
    let (s, _) = two().await;
    let held = s.u.reg.depth().held().clone();
    let mut w = s.start();
    let t = held.table();
    let other = t.records.iter().filter(|(x, _)| **x != WETH).find_map(|(_, r)| r.pools().next()).expect("курс другой монеты");
    let other = other.pool.reference.clone();
    s.u.reg.update(&WETH_USDT, |e| e.valid = false).unwrap();
    s.round(&mut w);
    let due = held.due();
    assert!(due.is_some());
    tokio::time::sleep(Duration::from_millis(1100)).await;
    swap(&s.u.reg, &other, 1);
    s.round(&mut w);
    assert_eq!(held.due(), due, "курс WETH на этом сроке ещё не сверен");
}

#[tokio::test]
async fn the_first_fill_takes_the_stale_mark_once() {
    let s = scene(true).await;
    let held = s.u.reg.depth().held().clone();
    held.invalidate();
    let mut w = s.start();
    let first = s.generation(WETH);
    swap(&s.u.reg, &WETH_USDT, 1);
    assert_eq!(s.round(&mut w).evaluated.len(), 1, "второй раз всё заново");
    assert_eq!(s.generation(WETH), first);

    // Владелец сменился посреди наполнения: таблица прежняя, отметка ждёт следующего круга.
    held.invalidate();
    rate_turn::seed(&s.c, &s.u.reg, &s.basis(), &|| false);
    assert_eq!(s.generation(WETH), first);
    swap(&s.u.reg, &WETH_USDT, 1);
    assert!(s.round(&mut w).evaluated.len() > s.with_counter(WETH));
    assert!(s.generation(WETH) > first);
}
