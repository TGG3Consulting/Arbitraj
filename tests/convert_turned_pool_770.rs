//! Файл: tests/convert_turned_pool_770.rs
//! Что проверяет: обмен выручки кругов DEX ↔ DEX (venues/bsc_dex/venue_convert.rs) продаёт базу, а не валюту обмена, — как бы пул ни был записан в реестре
//! (критик П4.3, К1). Цена пулов стенда 1: проверка цены обратный обмен не остановила бы. База — CAKE, валюта обмена — BTCB.
//! Кто вызывает: cargo test. От чего зависит: tests/{multicur_sell_for_common, route_common}, src/core/stack_depth.rs.

mod multicur_sell_for_common;
mod route_common;
#[path = "../src/core/stack_depth.rs"]
#[allow(dead_code)]
mod stack_depth;

use alloy::consensus::{Transaction, TxEnvelope};
use alloy::eips::eip2718::Decodable2718;
use alloy_primitives::{Address, hex};
use arb::core::types::{Asset, Cash, OwnPx, PoolRef, Side, TradeRequest, VenueId};
use arb::gateway::contract::Venue;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::BscDex;
use multicur_sell_for_common::*;
use route_common::{BTCB, CAKE};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use stack_depth::on_worker;

async fn converts(way: Way, hops: usize) {
    converts_with(way, hops, &[]).await;
}

async fn converts_with(way: Way, hops: usize, set: &[(&'static str, Value)]) {
    let (p, node) = shop_with(way).await;
    for (k, v) in set {
        put(&p.ctx, k, Scope::Venue(VENUE.into()), v.clone()).await;
    }
    let shop = BscDex::of(p);
    let cur = Asset { chain: None, ticker: "BTCB".into(), contract: Some(BTCB) };
    let qty = Decimal::from(QTY);
    let q = shop.dex_convert_quote(&cur, &cake(), qty).await.unwrap_or_else(|e| panic!("{way:?}: {e:?}"));
    let route = q.route.clone().unwrap();
    assert_eq!(route.legs.iter().map(|l| l.hops.len()).collect::<Vec<_>>(), [hops], "{way:?}");
    let out: Decimal = route.legs.iter().map(|l| l.expected_out).sum();
    assert!(out > Decimal::from(990) && out < Decimal::from(998), "{way:?}: {out}");
    let at = |p: &PoolRef| match p {
        PoolRef::Contract(a) => *a,
        p => panic!("пул — не контракт: {p:?}"),
    };
    *node.way.lock().unwrap() = (route.legs[0].hops.iter().map(|h| at(&h.pool)).collect(), BTCB);
    *node.out.lock().unwrap() = (out * Decimal::from(10u64.pow(18))).trunc().normalize().to_string().parse().unwrap();
    let req = TradeRequest {
        venue: VenueId(VENUE.into()), asset: cake(), side: Side::Sell, qty, worst_price: OwnPx::for_test(q.avg_price * Decimal::new(99, 2)), deal_id: "770к".into(),
        route: Some(route), exit_position: false, remeasure: None, cash: Cash::Base, client_id: None,
    };
    let done = shop.dex_convert_trade(&cur, req).await;
    let sent = node.sent.lock().unwrap().clone();
    let paid: Vec<(usize, usize)> = sent.iter().map(|raw| {
        let data = hex::encode(TxEnvelope::decode_2718(&mut raw.as_slice()).unwrap().input());
        let first = |a: Address| data.find(&hex::encode(a)).unwrap_or(usize::MAX);
        (first(CAKE), first(BTCB))
    }).collect();
    assert!(paid.iter().all(|(base, cur)| base < cur), "{way:?}: первой в пути обмена — валюта, а не база: {paid:?}");
    let done = done.unwrap_or_else(|e| panic!("{way:?}: {e:?}"));
    assert_eq!((sent.len(), done.filled_qty), (1, qty), "{way:?}");
}

#[test]
fn pool_recorded_on_the_base_side() {
    on_worker(converts(Way::EvenOwn, 1));
}

#[test]
fn pool_recorded_on_the_currency_side() {
    on_worker(converts(Way::EvenTurned, 1));
}

/// Газ обмена переводится в валюту обмена и по пулу, записанному ею.
#[test]
fn gas_by_pool_recorded_on_the_currency_side() {
    on_worker(converts(Way::EvenGas, 1));
}

/// Без графа перевёрнутые пулы видят и прямая, и умная котировка.
#[test]
fn quotes_without_graph_see_the_currency_side() {
    on_worker(async {
        for swap in ["direct", "smart"] {
            for (way, hops) in [(Way::EvenTurnedSmall, 1), (Way::EvenTwoSmall, 2)] {
                Box::pin(converts_with(way, hops, &[("dex.router_mode", json!("classic")), ("dex.swap_mode", json!(swap))])).await;
            }
        }
    });
}

/// Учёт газа при выборе пути переводит его и по пулу, записанному валютой обмена: котировка не отказывает.
#[test]
fn gas_aware_route_by_pool_of_the_currency_side() {
    on_worker(converts_with(Way::EvenGas, 1, &[("dex.route_gas_aware", json!(true))]));
}

#[test]
fn two_pools_with_the_last_on_the_currency_side() {
    on_worker(converts(Way::EvenTwo, 2));
}
