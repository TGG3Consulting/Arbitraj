//! Файл: tests/mids_750_common/deal.rs
//! Что делает: решение 750 — сделки записи mids_bsc_2026-12-28 (cells.json): маршрут из записанных пулов и та же сделка живой сборкой
//! бота (built): пути долей (exec/dry_paths.rs live_paths → exec/live.rs), шаги, минимумы.
//! Кто вызывает: tests/mids_750_{incident, refuse, route, gas, sides, bench}.rs. От чего зависит: arb::venues::bsc_dex::{exec, quote}.

use alloy_primitives::Address;
use rust_decimal::Decimal;
use serde_json::Value;

use arb::core::types::{DexRoute, PoolRef, RouteHop, RouteLeg, RouteMode, Side, TradeRequest, VenueId};
use arb::gateway::errors::GatewayResult;
use arb::venues::bsc_dex::exec::chain::{self, Step};
use arb::venues::bsc_dex::exec::{dry_paths, leg_min};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::path::Path;
use arb::venues::bsc_dex::quote::via::Via;

use super::{USDT, asset, coins, json_of, zero};

/// Сделка записи по имени.
pub fn cell(name: &str) -> Value {
    json_of("cells").as_array().unwrap().iter().find(|c| c["name"] == name).unwrap_or_else(|| panic!("нет сделки «{name}»")).clone()
}

pub fn pool_ref(v: &Value) -> PoolRef {
    PoolRef::Contract(v.as_str().unwrap().parse().unwrap())
}

/// Маршрут сделки записи: доли и пулы — ровно записанные (другой маршрут подставить нечем).
pub fn route(p: &Parts, c: &Value) -> DexRoute {
    let legs = c["legs"].as_array().unwrap();
    let total: Decimal = legs.iter().map(|l| coins(&l["amount_in"])).sum();
    let legs = legs.iter().map(|l| RouteLeg {
        share: coins(&l["amount_in"]) / total,
        hops: l["pools"].as_array().unwrap().iter().map(|r| {
            let e = p.registry.get(&pool_ref(r)).unwrap();
            RouteHop { family: e.family.id.into(), kind: e.pool.kind, pool: e.pool.reference, fee_mode: None }
        }).collect(),
        expected_out: coins(l["expected"].as_array().unwrap().last().unwrap()),
    }).collect();
    DexRoute { mode: RouteMode::Graph, legs, block: 1, gas_units: 0, executable: true, exec_note: None }
}

/// Сделка записи живой сборкой: (пути долей с количеством, шаги с минимумами). Ошибки — как у сборки бота.
pub async fn built(p: &Parts, c: &Value) -> GatewayResult<(Vec<(Path, Decimal)>, Vec<Vec<Step>>)> {
    let side = if c["side"] == "buy" { Side::Buy } else { Side::Sell };
    let coin: Address = c[if side == Side::Buy { "token_out" } else { "token_in" }].as_str().unwrap().parse().unwrap();
    let legs = c["legs"].as_array().unwrap();
    let qty = legs.iter().map(|l| if side == Side::Buy { coins(l["expected"].as_array().unwrap().last().unwrap()) } else { coins(&l["amount_in"]) }).sum();
    let (q, taxes) = (p.quoting(), zero());
    let v = Via { q: &q, coin, usdt: USDT, side, taxes: &taxes, coin_dec: 18, usdt_dec: 18 };
    let route = route(p, c);
    // Худшая цена не связывает: минимум сделки — от допуска проскальзывания, как в записи.
    let worst_price = if side == Side::Buy { Decimal::from(1_000_000) } else { Decimal::new(1, 6) };
    let req = TradeRequest {
        venue: VenueId("bsc_dex".into()), asset: asset("ТЕСТ", coin), side, qty, worst_price: arb::core::types::OwnPx::for_test(worst_price), deal_id: "тест-750".into(),
        route: Some(route.clone()), exit_position: false, remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    };
    let paths = dry_paths::live_paths(&v, &req, &route, false).await?;
    let mut steps = Vec::new();
    for (path, qty) in &paths {
        steps.push(chain::steps(&p.ctx, &req, path, *qty, (18, 18))?);
    }
    leg_min::set_leg_mins(&p.ctx, &req, paths.iter().map(|(x, q)| (x, *q)), &mut steps, None, (18, 18))?;
    Ok((paths, steps))
}
