//! Файл: tests/cycle_ghost_698.rs
//! Что проверяет: решение 698 — курс базы круга DEX ↔ DEX (quote/bases_liquid.rs fair) идёт через проверенные пулы: пул-призрак,
//! который обещает больше, чем в нём есть, не двигает курс, пока не проверен и когда проверку не прошёл; проверенных пулов нет —
//! берутся ждущие проверки. Пары Uniswap V2 Ethereum — запись tests/data/universe_rate_640.
//!
//! Условное: призрак — копия пары WETH — USDT с остатком USDT в 20 000 раз больше (как KNC на боте 27.12.2026); итоги проверок.
//! Кто вызывает: cargo test. От чего зависит: tests/{route_common, universe_rate_common}.

mod route_common;
mod universe_rate_common;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use arb::core::types::{PoolRef, PoolState};
use arb::venues::bsc_dex::check::state::Checks;
use arb::venues::bsc_dex::num::to_decimal;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::quote::bases_liquid::Liquid;
use arb::venues::bsc_dex::quote::cycle_rate::Rates;
use arb::venues::bsc_dex::quote::usd_path::Ladder;
use universe_rate_common::{Scene, USDT, WETH, WETH_USDT, copy, scene};

/// Курс WETH и сомнение в нём при итогах проверок `checks`; None в `checks` — без оценки, как до 694.
fn price(s: &Scene, checks: Option<&Checks>) -> (Decimal, bool) {
    let g = graph::build(&s.c, &s.u.reg, &s.t, 6).expect("граф записи");
    let rates = Rates::new_split(&g, &s.u.reg);
    let rates = match checks {
        Some(c) => rates.graded(c.clone()),
        None => rates,
    };
    let ladder = Ladder::new(&s.c, &g, USDT).unwrap();
    let l = Liquid::new(&s.c, &ladder);
    l.fair(&s.c, (&g, &rates, &ladder), 6, (WETH, 18, Decimal::ONE)).map(|x| (x.0, !x.1)).expect("курса нет")
}

fn passed(c: &Checks, r: &PoolRef) {
    c.update_pool(r, |f| {
        (f.gas_buy, f.gas_sell) = (Some(120_000), Some(120_000));
        (f.quoter.buy, f.quoter.sell) = (Some(Ok(())), Some(Ok(())));
        f.taxes = Some(route_common::clean_taxes());
    });
}

fn refused(c: &Checks, r: &PoolRef) {
    let why = || Some(Err("квотер откатился: в пуле нет монет".to_string()));
    c.update_pool(r, |f| (f.quoter.buy, f.quoter.sell) = (why(), why()));
}

/// Сцена с призраком: (сцена, пул призрака, настоящий курс WETH).
async fn haunted() -> (Scene, PoolRef, Decimal) {
    let s = scene(false).await;
    let real = s.u.reg.get(&WETH_USDT).unwrap();
    let PoolState::V2 { reserve0, reserve1 } = real.pool.state else { panic!("не V2") };
    let want = to_decimal(reserve1, 6).unwrap() / to_decimal(reserve0, 18).unwrap();
    let mut ghost = copy(&real, 7, (1, 1));
    if let PoolState::V2 { reserve1, .. } = &mut ghost.pool.state {
        *reserve1 *= U256::from(20_000);
    }
    let r = ghost.pool.reference.clone();
    assert_ne!(r, PoolRef::Contract(Address::ZERO));
    s.u.reg.put(ghost);
    (s, r, want)
}

fn near(a: Decimal, b: Decimal) -> bool {
    (a / b - Decimal::ONE).abs() < Decimal::new(2, 2)
}

#[tokio::test]
async fn an_unchecked_ghost_does_not_set_the_price() {
    let (s, _, want) = haunted().await;
    let (old, _) = price(&s, None);
    assert!(old > want * Decimal::from(1000), "сцена: призрак не завышал курс — {old} против {want}");
    let c = Checks::default();
    passed(&c, &WETH_USDT);
    let (got, doubt) = price(&s, Some(&c));
    assert!(!doubt, "курс через проверенный пул — без сомнений");
    assert!(near(got, want), "курс {got} вместо {want}");
}

#[tokio::test]
async fn a_refused_ghost_is_out_even_when_nothing_is_checked() {
    let (s, ghost, want) = haunted().await;
    let c = Checks::default();
    refused(&c, &ghost);
    let (got, _) = price(&s, Some(&c));
    assert!(near(got, want), "курс {got} вместо {want}");
}

/// Решение 697: сомнение снимает сама проверка — пулы монеты названы, и после их проверки сомнения нет.
#[tokio::test]
async fn doubt_names_the_pools_to_check() {
    let s = scene(false).await;
    let c = Checks::default();
    let asks = |c: &Checks| {
        let g = graph::build(&s.c, &s.u.reg, &s.t, 6).expect("граф записи");
        let rates = Rates::new_split(&g, &s.u.reg).graded(c.clone());
        let ladder = Ladder::new(&s.c, &g, USDT).unwrap();
        let l = Liquid::new(&s.c, &ladder);
        l.fair(&s.c, (&g, &rates, &ladder), 6, (WETH, 18, Decimal::ONE)).expect("курса нет");
        assert!(l.asks().0.is_empty(), "от этой цены ничего не зависит — проверять не просят");
        l.needs(WETH);
        l.asks()
    };
    let (pools, coins) = asks(&c);
    assert!((1..=4).contains(&pools.len()) && coins.contains(&WETH), "{pools:?} {coins:?}");
    pools.iter().for_each(|r| passed(&c, r));
    assert!(asks(&c).0.is_empty(), "проверенные пулы второй раз не просят");
}

#[tokio::test]
async fn unchecked_pools_still_give_a_price() {
    let s = scene(false).await;
    let (got, was) = (price(&s, Some(&Checks::default())), price(&s, None));
    assert_eq!(got.0, was.0);
    assert!(got.1 && !was.1, "курс через непроверенные пулы — под сомнением");
}
