//! Файл: tests/cross_common/mod.rs
//! Что делает: общее для тестов решения 594 — маршруты и котировки через пулы записи CAKE 29.10 (tests/route_common) и
//! наибольший объём пула в прочитанной карте тиков; ядро с адаптером DEX на этих пулах — live.rs.
//! Кто вызывает: tests/quote_after_594.rs, tests/ride_cross_594.rs, tests/ride_cross_tail_594.rs.
//! От чего зависит: tests/route_common, arb::core::types, arb::venues::bsc_dex.
#![allow(dead_code)]

pub mod live;

use alloy_primitives::{Address, U256};
use arb::core::types::{
    Asset, DexRoute, PoolRef, Quote, RouteHop, RouteLeg, RouteMode, Side, VenueId,
};
use arb::venues::bsc_dex::num;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::pool_quote;
use rust_decimal::Decimal;

use crate::route_common::CAKE;

pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

pub fn units(v: Decimal) -> U256 {
    num::to_units(v, 18).unwrap()
}

pub fn asset(ticker: &str, contract: Address) -> Asset {
    Asset {
        chain: None,
        ticker: ticker.into(),
        contract: Some(contract),
    }
}

pub fn entry(p: &Parts, a: Address) -> Entry {
    p.registry.get(&PoolRef::Contract(a)).unwrap()
}

/// Маршрут одной доли через пулы записи по порядку.
pub fn route(p: &Parts, pools: &[Address]) -> DexRoute {
    let hops = pools.iter().map(|a| {
        let e = entry(p, *a);
        RouteHop {
            fee_mode: None,
            family: e.family.id.into(),
            kind: e.pool.kind,
            pool: e.pool.reference,
        }
    });
    DexRoute {
        mode: RouteMode::Graph,
        legs: vec![RouteLeg {
            share: Decimal::ONE,
            hops: hops.collect(),
            expected_out: Decimal::ZERO,
        }],
        block: 1,
        gas_units: 0,
        executable: true,
        exec_note: None,
    }
}

/// Котировка продажи CAKE со средней ценой `avg` по маршруту.
pub fn cake_quote(p: &Parts, qty: Decimal, avg: Decimal, pools: &[Address]) -> Quote {
    Quote {
        venue: VenueId("bsc_dex".into()),
        asset: asset("CAKE", CAKE),
        side: Side::Sell,
        qty,
        fillable_qty: qty,
        avg_price: avg,
        costs: vec![],
        route: Some(route(p, pools)),
        signal_route: None,
        pick: None,
        at: chrono::Utc::now(),
        cash: arb::core::types::Cash::Base,
        raw: None,
    }
}

pub fn same(a: &Quote, b: &Quote) -> bool {
    serde_json::to_value(a).unwrap() == serde_json::to_value(b).unwrap()
}

/// Наибольший целый объём CAKE, который пул исполняет целиком в прочитанной карте тиков.
pub fn edge(p: &Parts, pool: Address) -> Decimal {
    let e = entry(p, pool);
    let whole = |x: u64| {
        let x = units(Decimal::from(x));
        pool_quote::swap(&p.ctx, &e, CAKE, true, x).is_ok_and(|r| r.complete)
    };
    let (mut lo, mut hi) = (1u64, 1u64 << 40);
    assert!(whole(lo) && !whole(hi));
    while hi - lo > 1 {
        let mid = lo + (hi - lo) / 2;
        if whole(mid) { lo = mid } else { hi = mid }
    }
    Decimal::from(lo)
}
