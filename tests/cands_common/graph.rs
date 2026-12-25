//! Файл: tests/cands_common/graph.rs
//! Что делает: котировка кандидата записи Т11 на объём настоящим маршрутизатором графа (сплит по путям); с `classic` — нет
//! пути в графе, тогда лучший одиночный, как у адаптера. Кто вызывает: tests/size_bounds_rules_644/eth.rs,
//! tests/split_exact_666.rs. От чего зависит: arb::venues::bsc_dex::quote.

use alloy_primitives::U256;
use arb::core::types::{Quote, Side};
use arb::gateway::errors::GatewayResult;
use arb::venues::bsc_dex::pools::mids::Mid;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::steps::Names;
use arb::venues::bsc_dex::quote::via::Via;
use arb::venues::bsc_dex::quote::{direct_route, graph_route};
use rust_decimal::Decimal;

use super::Cand;
use crate::upper_common::zero;

/// Котировка. Ошибки: как у маршрутизатора.
pub async fn quote(c: &Cand, side: Side, qty: Decimal, classic: bool) -> GatewayResult<Quote> {
    let q = c.parts.quoting();
    let (t, asset, w) = (zero(), c.pair.asset(), c.pair);
    let dec = |m: Mid| q.tokens.decimals_known(m.address).map(|x| (m, x));
    let mids: Vec<(Mid, u8)> = q.mids.active(&q.ctx).into_iter().filter_map(dec).collect();
    let names = Names {
        usdt: (w.cash.0, "USDT"),
        coin: (w.coin.0, "CAKE"),
        mids: &q.mids,
        gas: "BNB",
    };
    let v = Via {
        q: &q,
        coin: w.coin.0,
        usdt: w.cash.0,
        side,
        taxes: &t,
        coin_dec: w.coin.1,
        usdt_dec: w.cash.1,
    };
    let gas = U256::from(1_000_000_000u64);
    let graph = graph_route::quote(&v, &names, &asset, qty, gas).await;
    if graph.is_ok() || !classic {
        return graph;
    }
    let own = q.reg.by_pair(w.coin.0, w.cash.0);
    let keep = |_: &Entry| true;
    direct_route::quote(&v, &names, &asset, qty, own, &mids, &keep, gas).await
}
