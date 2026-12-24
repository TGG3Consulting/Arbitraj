//! Файл: tests/universe_rate_step_640.rs
//! Что делает: решение 640-б — сколько работы даёт обмен в пуле курса «WETH — USDT» при 6291 паре записи r11 (считается работа, не время):
//! 1. записанный обмен (в пределах шага) — граф переоценил один пул; условный сверх шага — все пулы со встречным WETH, один раз;
//! 2. отбор мелких на том же обмене пересчитал одну пару; сверх шага — пары со встречным WETH;
//! 6. в книге глубины нет памяти выходов пулов курса;
//! 9. при 60 пулах курса (59 — условные копии записанного) полная сборка делает не больше 8 свопов курса на пул.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/universe_rate_common, arb::venues::bsc_dex::{pools, quote}.

mod route_common;
mod universe_rate_common;

use std::collections::HashMap;
use std::sync::Arc;

use alloy_primitives::Address;

use arb::venues::bsc_dex::pools::rate_held;
use arb::venues::bsc_dex::quote::shallow_build::{State, pass};
use arb::venues::bsc_dex::quote::shallow_stamps::Slot;
use universe_rate_common::{Scene, USDT, WETH, WETH_USDT, copy, pairs, place, scene, swap, sync, syncs};

#[tokio::test]
async fn a_swap_within_the_step_touches_one_pool_and_beyond_it_every_dependent_once() {
    let s = scene(true).await;
    let mut w = s.start();
    let first = s.generation(WETH);
    assert!(first != 0, "курс WETH не удержан");
    let weth = s.with_counter(WETH);
    assert!(weth > 5000, "встречный WETH у {weth} пулов — сцена не та");

    let own = syncs();
    assert_eq!(own.len(), 2, "в записи два обмена WETH — USDT");
    for to in own {
        sync(&s.u.reg, &WETH_USDT, to);
        assert_eq!(s.round(&mut w).evaluated.len(), 1, "обмен в пределах шага");
    }
    assert_eq!(s.generation(WETH), first);

    swap(&s.u.reg, &WETH_USDT, 200);
    let moves = s.u.reg.depth().held().moves();
    let out = s.round(&mut w);
    assert_eq!((out.evaluated.len(), out.changed), (weth + 1, 1), "сверх шага — все зависимые и сам пул");
    assert_eq!(s.u.reg.depth().held().moves(), moves + 1);
    assert!(s.generation(WETH) > first);
    // Дальше курс снова стоит: следующий мелкий обмен — один пул.
    swap(&s.u.reg, &WETH_USDT, 1);
    assert_eq!(s.round(&mut w).evaluated.len(), 1);
    assert_eq!(s.u.reg.depth().memory().1, 0, "память выходов пулов курса у слотов книги");
}

/// Слоты отбора по парам записи.
fn slots(s: &Scene, all: &[(Address, Address)]) -> HashMap<(Address, Address), Arc<Slot>> {
    let memo = s.u.reg.shallow_memo().stamps();
    all.iter().filter_map(|p| Some((*p, memo.get(p)?))).collect()
}

#[tokio::test]
async fn the_shallow_selection_recounts_one_pair_within_the_step() {
    let s = scene(true).await;
    let mut w = s.start();
    let mut all: Vec<(Address, Address)> = s.u.reg.snapshot().iter().map(|e| (e.coin, e.usdt)).collect();
    all.sort();
    all.dedup();
    let mut st = State::default();
    pass(&s.c, &s.u.reg, &s.t, &mut st);
    s.round(&mut w);
    pass(&s.c, &s.u.reg, &s.t, &mut st);
    let was = slots(&s, &all);
    assert_eq!(was.len(), all.len());
    let changed = |now: &HashMap<(Address, Address), Arc<Slot>>| -> Vec<(Address, Address)> {
        all.iter().filter(|p| !Arc::ptr_eq(&was[*p], &now[*p])).copied().collect()
    };

    sync(&s.u.reg, &WETH_USDT, syncs()[0]);
    s.round(&mut w);
    pass(&s.c, &s.u.reg, &s.t, &mut st);
    assert_eq!(changed(&slots(&s, &all)), [(WETH, USDT)], "обмен в пределах шага");

    swap(&s.u.reg, &WETH_USDT, 200);
    s.round(&mut w);
    pass(&s.c, &s.u.reg, &s.t, &mut st);
    let weth = all.iter().filter(|p| p.1 == WETH).count();
    assert_eq!(changed(&slots(&s, &all)).len(), weth + 1, "сверх шага — пары со встречным WETH и сама пара курса");
}

#[tokio::test]
async fn sixty_rate_pools_cost_at_most_eight_swaps_per_pool() {
    let s = place(true).await;
    let list = pairs(&s.c);
    let rate = list.iter().find(|e| e.pool.reference == WETH_USDT).unwrap().clone();
    for e in list {
        s.u.reg.put(e);
    }
    // Условное: 59 копий пула курса, каждая мельче прежней и с чуть лучшей ценой.
    for n in 1..60u64 {
        s.u.reg.put(copy(&rate, n, (1000 - n * 10, 1000)));
    }
    s.start();
    let held = s.u.reg.depth().held().table();
    let r = held.record(USDT, WETH).expect("курс WETH удержан");
    assert_eq!(r.pools().count(), 60);
    assert!(r.rate.pools.len() <= 4, "лидеров {}", r.rate.pools.len());
    assert!(rate_held::rule(&s.c).is_some());
    let priced = s.u.reg.snapshot().iter().filter(|e| e.usdt != USDT).count() as u64;
    let swaps = s.u.reg.depth().rate_swaps();
    assert!(swaps > 0 && swaps <= priced * 8, "свопов {swaps} на {priced} пулов");
}
