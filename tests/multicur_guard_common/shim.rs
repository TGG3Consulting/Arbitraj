//! Файл: tests/multicur_guard_common/shim.rs
//! Что делает: решение 770 — вызовы ядра, у которых сменились только типы (пара вместо монеты, валюта параметром, Px вместо числа).
//! Сценарии multicur_guard_770.rs зовут их отсюда и потому одни и те же на прежней и новой сборке: снимок прежней сборки снят той
//! же программой, где этот файл — с прежними типами.
//! Кто вызывает: tests/multicur_guard_770.rs, buyer.rs. От чего зависит: arb::core, arb::gateway.
#![allow(dead_code)]

use arb::core::Core;
use arb::core::ask::View;
use arb::core::exec_book::{self, Book};
use arb::core::frozen::Frozen;
use arb::core::op_error::OpError;
use arb::core::size::Fail;
use arb::core::trade_ops;
use arb::core::types::*;
use arb::core::worst::{self, Worst};
use arb::gateway::frozen::{FrozenBook, QuoteSnapshot};
use rust_decimal::Decimal;

/// Что адаптер получает вместо монеты.
pub type On = Pair;
/// Снимок стороны в расчёте и в стакане ордера.
pub type Snap = View;

const BASE: Cash = Cash::Base;

pub fn coin(on: &On) -> &Asset {
    on.asset()
}

pub fn snap(b: FrozenBook) -> Snap {
    let s: QuoteSnapshot = std::sync::Arc::new(b);
    View::over(s)
}

/// Стакан той пары, о которой спросили: у пары во второй валюте — её подпись и комиссия в ней, цены стенда те же.
pub fn mark(on: &On, mut b: FrozenBook) -> FrozenBook {
    if let Cash::Named(t) = on.cash() {
        b.book.cash = on.cash().clone();
        if b.fee.asset == "USDT" {
            b.fee.asset = t.to_string();
        }
    }
    b
}

/// Валюта одна — обе цены равны.
fn one(p: Px) -> Decimal {
    assert_eq!(p.own.get(), p.unit.get());
    p.own.get()
}

pub fn worst_price(core: &Core, v: &VenueId, a: &Asset, side: Side, qty: Decimal, avg: Decimal) -> Result<Decimal, String> {
    worst::worst_price(core, v, a, &BASE, side, qty, avg).map(one)
}

pub async fn worst_order(core: &Core, v: &VenueId, a: &Asset, side: Side, qty: Decimal, avg: Decimal) -> Result<Worst, OpError> {
    worst::worst_order(core, v, a, &BASE, side, qty, avg).await
}

pub async fn book(core: &Core, v: &VenueId, a: &Asset, side: Side) -> Result<Book, OpError> {
    exec_book::book(core, v, a, &BASE, side).await
}

pub fn forget(core: &Core, v: &VenueId, a: &Asset, side: Side) {
    exec_book::forget(core, v, a, &BASE, side);
}

pub async fn priced(b: &Book, qty: Decimal) -> Quote {
    b.snap.price(qty).await.unwrap()
}

pub fn plan_worst(core: &Core, v: &VenueId, a: &Asset, side: Side, qty: Decimal, avg: Decimal, f: Option<&Frozen>) -> Result<Decimal, Fail> {
    arb::core::costs_quote::worst(core, v, a, &BASE, side, qty, avg, f).map(OwnPx::get)
}

/// Счётчик пополнений биржи покупки.
pub fn epoch(d: &Direction) -> u64 {
    arb::core::route_funds::epoch(&d.buy_on, &d.buy_cash)
}

/// trade_seen: худшая цена плана — числом. Возвращает: итог и худшую цену ордера.
#[allow(clippy::too_many_arguments)]
pub async fn trade_seen(core: &Core, v: &VenueId, a: &Asset, side: Side, qty: Decimal, avg: Decimal, plan: Option<Decimal>, cap: Option<Decimal>, book: Option<Book>) -> (Result<TradeResult, OpError>, Option<Worst>) {
    let mut seen = None;
    let plan = plan.map(OwnPx::for_test);
    let r = trade_ops::trade_seen(core, "770-TRADE", v, a, side, qty, &BASE, None, avg, plan, cap, book, &mut seen, None, None, false).await;
    (r, seen)
}

/// Худшая цена плана для лимита ордера — тип прежней или новой сборки.
pub type Own = OwnPx;

pub fn own_worst(c: &arb::core::costs::Calc) -> Own {
    c.own_buy_worst()
}

pub fn live_worst(live: &arb::core::costs_source::Live<'_>, dir: &Direction, sell: bool, qty: Decimal, avg: Decimal) -> Result<Decimal, Fail> {
    use arb::core::costs_source::Source;
    live.worst(dir, sell, qty, avg).map(OwnPx::get)
}

/// Событие «пары биржи» с временем справочника «сейчас».
pub fn pairs(venue: VenueId, tickers: Vec<String>, pairs: Vec<arb::gateway::events::SpotPairState>) -> arb::gateway::events::MarketEvent {
    arb::gateway::events::MarketEvent::SpotPairs { venue, tickers, pairs, loaded_at: chrono::Utc::now(), cut: vec![] }
}

/// Замер цены в ряд σ, окно 60 минут.
pub fn sample(vol: &mut arb::core::vol::Volatility, v: &VenueId, a: &Asset, side: Side, partner: &VenueId, p: Decimal, at: chrono::DateTime<chrono::Utc>) {
    vol.sample(v, a, &BASE, side, partner, p, at, Some(60));
}
