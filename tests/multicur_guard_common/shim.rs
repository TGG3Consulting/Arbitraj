//! Прежние типы для снимков multicur_guard_770 (только временная ветка test/multicur-snap-770).
#![allow(dead_code)]

use arb::core::Core;
use arb::core::exec_book::{self, Book};
use arb::core::frozen::Frozen;
use arb::core::op_error::OpError;
use arb::core::size::Fail;
use arb::core::trade_ops;
use arb::core::types::*;
use arb::core::worst::{self, Worst};
use arb::gateway::frozen::{FrozenBook, QuoteSnapshot};
use rust_decimal::Decimal;

pub type On = Asset;
pub type Snap = QuoteSnapshot;
pub type Own = Decimal;

pub fn coin(on: &On) -> &Asset {
    on
}

pub fn snap(b: FrozenBook) -> Snap {
    std::sync::Arc::new(b)
}

pub fn worst_price(core: &Core, v: &VenueId, a: &Asset, side: Side, qty: Decimal, avg: Decimal) -> Result<Decimal, String> {
    worst::worst_price(core, v, a, side, qty, avg)
}

pub async fn worst_order(core: &Core, v: &VenueId, a: &Asset, side: Side, qty: Decimal, avg: Decimal) -> Result<Worst, OpError> {
    worst::worst_order(core, v, a, side, qty, avg).await
}

pub async fn book(core: &Core, v: &VenueId, a: &Asset, side: Side) -> Result<Book, OpError> {
    exec_book::book(core, v, a, side).await
}

pub fn forget(core: &Core, v: &VenueId, a: &Asset, side: Side) {
    exec_book::forget(core, v, a, side);
}

pub async fn priced(b: &Book, qty: Decimal) -> Quote {
    b.snap.quote(qty).await.unwrap()
}

pub fn plan_worst(core: &Core, v: &VenueId, a: &Asset, side: Side, qty: Decimal, avg: Decimal, f: Option<&Frozen>) -> Result<Decimal, Fail> {
    arb::core::costs_quote::worst(core, v, a, side, qty, avg, f)
}

#[allow(clippy::too_many_arguments)]
pub async fn trade_seen(core: &Core, v: &VenueId, a: &Asset, side: Side, qty: Decimal, avg: Decimal, plan: Option<Decimal>, cap: Option<Decimal>, book: Option<Book>) -> (Result<TradeResult, OpError>, Option<Worst>) {
    let mut seen = None;
    let r = trade_ops::trade_seen(core, "770-TRADE", v, a, side, qty, None, avg, plan, cap, book, &mut seen, None, None, false).await;
    (r, seen)
}

pub fn own_worst(c: &arb::core::costs::Calc) -> Own {
    c.buy_worst
}

pub fn live_worst(live: &arb::core::costs_source::Live<'_>, dir: &Direction, sell: bool, qty: Decimal, avg: Decimal) -> Result<Decimal, Fail> {
    use arb::core::costs_source::Source;
    live.worst(dir, sell, qty, avg)
}

/// Событие «пары биржи» с временем справочника «сейчас».
pub fn pairs(venue: VenueId, tickers: Vec<String>, pairs: Vec<arb::gateway::events::SpotPairState>) -> arb::gateway::events::MarketEvent {
    arb::gateway::events::MarketEvent::SpotPairs { venue, tickers, pairs, loaded_at: chrono::Utc::now() }
}

/// Замер цены в ряд σ, окно 60 минут.
pub fn sample(vol: &mut arb::core::vol::Volatility, v: &VenueId, a: &Asset, side: Side, partner: &VenueId, p: Decimal, at: chrono::DateTime<chrono::Utc>) {
    vol.sample(v, a, side, partner, p, at, Some(60));
}
