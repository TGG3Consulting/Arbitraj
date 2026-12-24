//! Файл: tests/t159_bound_empty_632.rs
//! Что проверяет: решение 632 (venues/bsc_dex/quote/bound_empty.rs) на записи Т11 (tests/data/t159_cands, формат — шапка
//! tests/t159_candidates_t11.rs):
//! - пустой пул V3 не отдаёт ничего ни при каком посчитанном входе и выходе, посчитанные обмены есть;
//! - тот же пул с ликвидностью 1 (задаёт тест) не исключается — такой пул отключает верх, как раньше;
//! - один тик на текущем или выше него открывает только свою сторону обмена;
//! - отсев 372 исключает пустые пулы только по просьбе (gateway/rate_bound.rs without_empty), без неё ответ прежний.
//!
//! Порядок включения в ядре — tests/core_sieve_trim_632.rs.
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, tests/upper_common, tests/cands_common.

mod cands_common;
mod route_common;
mod upper_common;

use std::collections::BTreeMap;

use alloy_primitives::U256;
use arb::core::sieve_trim::changed;
use arb::core::types::{PoolState, Side};
use arb::gateway::rate_bound::{RateBound, without_empty};
use arb::venues::bsc_dex::frozen_upper::line;
use arb::venues::bsc_dex::math::tick_math::sqrt_ratio_at_tick;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::ticks::{TickData, TickMap};
use arb::venues::bsc_dex::quote::bound::bound_now;
use arb::venues::bsc_dex::quote::bound_empty::barren;
use arb::venues::bsc_dex::quote::pool_quote::swap;
use cands_common::{load, put, records};
use rust_decimal::Decimal;
use upper_common::ask;

/// Отказ верха из-за пула с ценой у края диапазона: у верхнего курс не помещается в число, у нижнего цена округляется до
/// нуля. В записи есть оба; какой встретится первым, зависит от порядка пулов в реестре.
const EDGE: [&str; 2] = ["overflow", "pool_kind"];

#[tokio::test]
async fn empty_pools_give_nothing_and_live_ones_still_refuse() {
    for dir in records() {
        let c = load(&dir).await;
        let first = ask(None, Decimal::ONE, Decimal::ZERO);
        let buy = || line(&c.parts.quoting(), &c.pair.asset(), Side::Buy, &first);
        let mut done = 0;
        for e in &c.empty {
            for token in [e.pool.token0, e.pool.token1] {
                assert!(barren(e, token), "{:?}", e.pool.reference);
                for (exact_in, digits) in
                    [(true, 0), (true, 6), (true, 24), (false, 0), (false, 18)]
                {
                    let amount = U256::from(10u8).pow(U256::from(digits));
                    if let Ok(r) = swap(&c.parts.ctx, e, token, exact_in, amount) {
                        done += 1;
                        assert!(r.amount_out.is_zero() && !r.complete, "{r:?}");
                    }
                }
            }
        }
        assert!(done > 0, "{}: ни один обмен не посчитан", dir.display());
        assert!(buy().is_ok(), "{}: {:?}", dir.display(), buy().err());
        // Цена у края диапазона и ликвидность 1: пул не пуст — исключать нельзя.
        let mut edges = 0;
        for mut e in c.empty.clone() {
            let PoolState::V3 {
                liquidity, tick, ..
            } = &mut e.pool.state
            else {
                continue;
            };
            *liquidity = 1;
            if tick.abs() < 800_000 {
                continue;
            }
            assert!(!barren(&e, e.pool.token0) && !barren(&e, e.pool.token1));
            put(&c.parts, e);
            edges += 1;
        }
        assert!(edges > 0, "пулов у края диапазона нет");
        let class = buy().err().map(|w| w.0);
        let refused = class.is_some_and(|c| EDGE.contains(&c));
        assert!(refused, "{}: {class:?}", dir.display());
    }
}

/// Пустой пул записи с одним тиком (ставит тест): на текущем тике обмен есть только токен0 → токен1, выше него — только
/// обратно. Перепутанные «не выше текущего» и «выше текущего» здесь падают.
#[tokio::test]
async fn one_tick_opens_only_its_side() {
    let c = load(&records()[0]).await;
    let near =
        |e: &&Entry| matches!(e.pool.state, PoolState::V3 { tick, .. } if tick.abs() < 100_000);
    let base = c.empty.iter().find(near).expect("пустой пул не у края");
    let map = base.ticks.clone().expect("карта тиков");
    let PoolState::V3 { tick: now, .. } = base.pool.state else {
        unreachable!()
    };
    let tick = now.div_euclid(map.spacing) * map.spacing;
    let big = 1_000_000_000_000_000_000i128;
    // Верхняя граница позиции — на текущем тике (net < 0), нижняя — на следующем выше (net > 0).
    for (at, net, opens_down) in [(tick, -big, true), (tick + map.spacing, big, false)] {
        let mut e = base.clone();
        e.pool.state = PoolState::V3 {
            sqrt_price_x96: sqrt_ratio_at_tick(tick).unwrap(),
            liquidity: 0,
            tick,
        };
        let gross = net.unsigned_abs();
        let ticks = BTreeMap::from([(at, TickData { gross, net })]);
        e.ticks = Some(TickMap {
            ticks: ticks.into(),
            ..map.clone()
        });
        for (token, down) in [(e.pool.token0, true), (e.pool.token1, false)] {
            let opens = down == opens_down;
            assert_eq!(
                barren(&e, token),
                !opens,
                "тик {at} при {tick}, вниз {down}"
            );
            let r = swap(&c.parts.ctx, &e, token, true, U256::from(big)).expect("обмен");
            assert_eq!(
                !r.amount_out.is_zero(),
                opens,
                "тик {at} при {tick}, вниз {down}: {r:?}"
            );
        }
    }
}

/// Отсев 372 на записи: без просьбы ответ прежний (отказ), без пустых пулов — тот же верх, что первая прямая.
#[tokio::test]
async fn rate_bound_drops_empty_pools_only_on_request() {
    let mut refused = 0;
    for dir in records() {
        let c = load(&dir).await;
        for side in [Side::Sell, Side::Buy] {
            let ask_bound = || bound_now(&c.parts, &c.pair.asset(), side);
            let was = ask_bound();
            let now = without_empty(async { ask_bound() }).await;
            assert_eq!(ask_bound(), was, "ответ без просьбы прежний");
            let now = match now {
                RateBound::Bound(b) => b,
                other => panic!("{}: {side:?}: {other:?}", dir.display()),
            };
            let first = ask(None, Decimal::ONE, Decimal::ZERO);
            let l = line(&c.parts.quoting(), &c.pair.asset(), side, &first).unwrap();
            assert_eq!((now.rho, now.pools), (l.slope, l.pools.len()));
            match was {
                RateBound::Bound(b) => assert!(b.rho >= now.rho && b.pools > now.pools),
                RateBound::NotApplicable { class, .. } => {
                    assert!(EDGE.contains(&class), "{}: {class}", dir.display());
                    // Ядро считает такой отказ следствием пустых пулов.
                    assert!(changed(Err(class), &now), "{class}");
                    refused += 1;
                }
            }
        }
    }
    assert_eq!(refused, 10, "прежний отсев: покупка у 8, продажа у 2");
}
