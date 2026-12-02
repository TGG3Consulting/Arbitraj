//! Optional builder budget from a final trade decision and an already received market book.
use super::{
    engine::{Core, rd},
    types::{Direction, VenueId},
};
use crate::{
    gateway::{contract::VenueKind, tip_budget::ProfitBudget},
    settings::{evm_profiles::LEDGER_QUOTE, read::At},
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

pub(super) fn admitted(
    core: &Core,
    venue: &VenueId,
    direction: &Direction,
    invested: Decimal,
    net: Decimal,
    at: DateTime<Utc>,
    gross: Option<Decimal>,
) -> Option<ProfitBudget> {
    if !core.inner.deps.settings.matrix_tips_enabled()
        || net <= Decimal::ZERO
        || super::trade_ops::kind(core, venue).ok()? != VenueKind::Dex
    {
        return None;
    }
    let store = &core.inner.deps.settings;
    let (abs, pct) =
        super::venue_dir::thresholds(store, super::venue_dir::of(core, direction)).ok()?;
    let min = abs
        .max(
            invested
                .checked_mul(pct)?
                .checked_div(Decimal::ONE_HUNDRED)?,
        )
        .max(Decimal::ZERO);
    if net <= min {
        return None;
    }
    let ticker = super::gas_ticker::at(store, venue).ok()?;
    let limit = |name, v: &VenueId| {
        store
            .integer(
                name,
                At {
                    venue: Some(&v.0),
                    coin: None,
                },
            )
            .ok()
    };
    let swap_expires = ProfitBudget::deadline(at, limit("feed.stale_after_ms", venue)?)?;
    for cex in core.cex_ids() {
        if super::balance_sell_check::quote_of(core, &cex)
            .ok()
            .as_deref()
            != Some(LEDGER_QUOTE)
        {
            continue;
        }
        let Some(ttl) = limit("venue.book_stale_ms", &cex) else {
            continue;
        };
        let market = rd(&core.inner.market);
        let Some(book) = market.book(&cex, &ticker) else {
            continue;
        };
        let Some(expires) = ProfitBudget::deadline(book.received_at, ttl) else {
            continue;
        };
        let Some(level) = book.asks.first().filter(|a| {
            a.price > Decimal::ZERO && a.qty.checked_mul(a.price).is_some_and(|value| value >= net)
        }) else {
            continue;
        };
        return Some(ProfitBudget {
            profit_usdt: net,
            min_usdt: min,
            planned_gross: gross,
            native_usdt: Some(level.price),
            expires: expires.min(swap_expires),
        });
    }
    None
}
