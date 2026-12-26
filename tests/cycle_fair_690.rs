//! Файл: tests/cycle_fair_690.rs
//! Что проверяет: решение 690 — деньги круга DEX ↔ DEX на парах Uniswap V2 Ethereum (запись tests/data/universe_rate_640) и двух
//! парах SLP — WETH (резервы прочитаны с узла 26.12.2026, блок 26717228):
//! - курс базы (quote/bases_liquid.rs fair): кривой мелкий пул не занижает его, как наименьший выход; пустой пул
//!   «монета — USDT» не закрывает собой пулы «монета — WETH»; монета за миллионные доли доллара получает точный курс;
//! - вход круга (quote/cycle.rs eval) у монеты с 0 знаков — целое число: 3,00004 SLP нет, убытка из доли единицы нет.
//!
//! Условное: копия пары WETH — USDT с ценой на треть ниже; пара SLP — USDT с остатками 164 SLP и 0,072 USDT (дороже вдвое).
//! Кто вызывает: cargo test. От чего зависит: tests/{route_common, universe_rate_common}.

mod route_common;
mod universe_rate_common;

use alloy_primitives::{Address, U256, address};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{PoolRef, PoolState};
use arb::venues::bsc_dex::num::to_decimal;
use arb::venues::bsc_dex::pools::graph;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::bases_liquid::Liquid;
use arb::venues::bsc_dex::quote::cycle;
use arb::venues::bsc_dex::quote::cycle_rate::Rates;
use arb::venues::bsc_dex::quote::route_calc::Leg;
use arb::venues::bsc_dex::quote::select::Usable;
use arb::venues::bsc_dex::quote::usd_path::Ladder;
use universe_rate_common::{Scene, USDT, WETH, WETH_USDT, copy, scene, set};

/// 0 знаков после запятой.
const SLP: Address = address!("0xcc8fa225d80b9c7d42f96e9570156c65d6caaa25");
const UNI: Address = address!("0x3ddbbfd2cf0120f6e98ea0d44aed3475c385f0e9");
const SUSHI: Address = address!("0x8597fa0773888107e2867d36dd87fe5bafeab328");
const DEAD: Address = address!("0x0000000000000000000000000000000000000690");

/// Пара V2 по образцу пары записи: монета, встречный токен и их остатки.
fn pair(like: &Entry, at: Address, (coin, x): (Address, u128), (other, y): (Address, u128)) -> Entry {
    let mut e = like.clone();
    e.pool.reference = PoolRef::Contract(at);
    (e.coin, e.usdt) = (coin, other);
    let (a, b) = if coin < other { ((coin, x), (other, y)) } else { ((other, y), (coin, x)) };
    (e.pool.token0, e.pool.token1) = (a.0, b.0);
    e.pool.state = PoolState::V2 { reserve0: U256::from(a.1), reserve1: U256::from(b.1) };
    e
}

fn slp(like: &Entry) -> [Entry; 2] {
    [
        pair(like, UNI, (SLP, 328_701), (WETH, 75_440_000_000_000_000)),
        pair(like, SUSHI, (SLP, 9_109_432), (WETH, 2_077_535_000_000_000_000)),
    ]
}

/// (наименьший выход, как до 690; курс fair) за одну монету.
fn both(s: &Scene, coin: Address, dec: u8) -> (Option<Decimal>, Decimal) {
    let g = graph::build(&s.c, &s.u.reg, &s.t, 6).expect("граф записи");
    let (rates, ladder) = (Rates::new_split(&g, &s.u.reg), Ladder::new(&s.c, &g, USDT).unwrap());
    let (l, env) = (Liquid::new(&s.c, &g, &ladder), (&g, &rates, &ladder));
    let of = (coin, dec, Decimal::ONE);
    let old = l.price(&s.c, env, 6, of, true).map(|x| x.0);
    (old, l.fair(&s.c, env, 6, of).expect("курса нет"))
}

fn close(a: Decimal, b: Decimal, pct: i64) -> bool {
    (a / b - Decimal::ONE).abs() < Decimal::new(pct, 2)
}

#[tokio::test]
async fn one_crooked_pool_does_not_cheapen_the_base() {
    let s = scene(false).await;
    let real = s.u.reg.get(&WETH_USDT).unwrap();
    let PoolState::V2 { reserve0, reserve1 } = real.pool.state else { panic!("не V2") };
    let want = to_decimal(reserve1, 6).unwrap() / to_decimal(reserve0, 18).unwrap();
    let mut bad = copy(&real, 7, (1, 2));
    if let PoolState::V2 { reserve1, .. } = &mut bad.pool.state {
        *reserve1 = *reserve1 * U256::from(2) / U256::from(3);
    }
    s.u.reg.put(bad);
    let (old, new) = both(&s, WETH, 18);
    assert!(old.unwrap() < want * Decimal::new(7, 1), "сцена: прежний курс не занижен — {old:?}");
    assert!(close(new, want, 1), "курс {new} вместо {want}");
}

#[tokio::test]
async fn an_empty_direct_pool_does_not_hide_deep_ones() {
    let s = scene(false).await;
    [&s.u.tokens, &s.p.tokens, &s.t].into_iter().for_each(|t| t.remember_decimals(SLP, 0));
    // У пары с 2,08 WETH в полосе 2 % около 30 USD — порог сцены (100) её прячет.
    set(&s.p, "dex.min_pool_liquidity_usd", json!(10)).await;
    let real = s.u.reg.get(&WETH_USDT).unwrap();
    let (_, weth) = both(&s, WETH, 18);
    let want = weth * Decimal::new(2_077_535, 6) / Decimal::from(9_109_432);
    slp(&real).into_iter().for_each(|e| s.u.reg.put(e));
    let (_, clean) = both(&s, SLP, 0);
    assert!(close(clean, want, 2), "без пустого пула: {clean} вместо {want}");
    s.u.reg.put(pair(&real, DEAD, (SLP, 164), (USDT, 72_000)));
    let (_, got) = both(&s, SLP, 0);
    assert!(close(got, want, 2), "с пустым пулом: {got} вместо {want}");
}

#[tokio::test]
async fn a_coin_without_fractions_enters_the_circle_whole() {
    let s = scene(false).await;
    let real = s.u.reg.get(&WETH_USDT).unwrap();
    let [a, b] = slp(&real);
    let usable = || Usable {
        one_share_only: false,
        gas: 1,
        hook_pct: Decimal::ZERO,
        tax_pct: Decimal::ZERO,
        hook: Default::default(),
    };
    let leg = |entry: Entry, (token_in, dec_in): (Address, u8), (token_out, dec_out): (Address, u8)| Leg {
        entry,
        usable: usable(),
        token_in,
        token_out,
        dec_in,
        dec_out,
    };
    let legs = [leg(a, (SLP, 0), (WETH, 18)), leg(b, (WETH, 18), (SLP, 0))];
    let eval = |x: Decimal| cycle::eval(&s.c, &legs, x).unwrap();
    let odd = eval(Decimal::new(300_004, 5));
    assert_eq!((odd.coins, odd.usdt), (Decimal::from(3), Decimal::from(3)));
    // Настоящий убыток круга виден на целых суммах: сверено с формулой пары по тем же резервам.
    assert_eq!(eval(Decimal::from(1000)).usdt, Decimal::from(997));
    assert_eq!(eval(Decimal::from(10_000)).usdt, Decimal::from(9698));
}
