//! Файл: tests/replay_scale_common/calc.rs
//! Что делает: входы записанных расчётов для тестов масштаба: стакан CAKE из записанного кадра BingX, котировка
//! стороны по стакану (как tests/cycle_replay.rs), признак стороны DEX — маршрут (прямой, один пул V2).
//! Кто вызывает: tests/replay_scale_common/mod.rs.
//! От чего зависит: arb (core::window_at, gateway::frozen, core::types).

use alloy_primitives::Address;
use arb::core::types::{
    DexRoute, OrderBook, PoolKind, PoolRef, RouteHop, RouteLeg, RouteMode, Side, VenueId,
};
use arb::core::window_at::books_before;
use arb::gateway::frozen::{BookFee, FrozenBook};
use arb::settings::value::Scope;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::{cake, decode, frame, msgs};

/// Стакан CAKE из записанного кадра на момент.
pub fn book(ns: i64, v: &str) -> OrderBook {
    let rows = vec![frame(v, "Book", ns - 1, &msgs()[0])];
    let v = VenueId(v.into());
    let mut b = books_before(&rows, std::slice::from_ref(&v), &cake(), ns, &decode);
    b.remove(&v).unwrap().unwrap().book
}

/// Котировка стороны по стакану (как tests/cycle_replay.rs); venue — площадка котировки.
pub fn quote(b: &OrderBook, side: Side, venue: &str) -> Value {
    let (per_coin, asset) = if side == Side::Buy {
        (true, "CAKE")
    } else {
        (false, "USDT")
    };
    let fb = FrozenBook {
        venue: b.venue.clone(),
        asset: cake(),
        side,
        fee: BookFee {
            rate: "0.001".parse().unwrap(),
            per_coin,
            asset: asset.into(),
            paid_in: None,
        },
        book: b.clone(),
        taken_at: b.received_at,
    };
    let mut q = serde_json::to_value(fb.price("30".parse().unwrap())).unwrap();
    q["venue"] = json!(venue);
    q
}

/// Маршрут DEX (форма маршрута: прямой, один пул V2) — только признак стороны DEX.
pub fn route() -> Value {
    let r = DexRoute {
        mode: RouteMode::Direct,
        legs: vec![RouteLeg {
            share: Decimal::ONE,
            hops: vec![RouteHop {
                fee_mode: None,
                family: "pancakeswap_v2".into(),
                kind: PoolKind::V2,
                pool: PoolRef::Contract(Address::repeat_byte(0x4c)),
            }],
            expected_out: Decimal::ZERO,
        }],
        block: 1,
        gas_units: 0,
        executable: true,
        exec_note: None,
    };
    serde_json::to_value(r).unwrap()
}

/// Настройки модели (как tests/cycle_replay.rs) и биржам/DEX — котируемая монета и доля глубины.
pub fn settings() -> Vec<(&'static str, Scope, Value)> {
    let g = |n: &'static str, v: Value| (n, Scope::Global, v);
    let mut list = vec![
        g("money.min_profit_usd", json!(0.01)),
        g("money.min_profit_pct", json!(0.01)),
        g("size.bisect_steps", json!(30)),
        g("size.grid_points", json!(20)),
        g("size.refine_steps", json!(30)),
        g("size.tolerance_pct", json!(0.1)),
        g("size.max_evals", json!(300)),
        g("profit.price_move_k", json!(1)),
    ];
    for v in ["bingx", "mexc", "bsc_dex"] {
        list.push(("venue.quote_asset", Scope::Venue(v.into()), json!("USDT")));
        list.push(("profit.liquidity_share_h", Scope::Venue(v.into()), json!(1)));
    }
    list
}
