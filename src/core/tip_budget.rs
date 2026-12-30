//! Optional builder budget from a final trade decision and an already received market book.
use super::{
    engine::Core,
    types::{Direction, VenueId},
};
use crate::{
    gateway::{contract::VenueKind, tip_budget::ProfitBudget},
    settings::read::At,
};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

/// Решения 627 и 643: у покупки сети с профилем (не BSC) своя матрица или доля чаевых — бюджет нужен и без матрицы каналов.
fn buy_share(core: &Core, venue: &VenueId, gross: Option<(super::types::Side, Decimal)>) -> bool {
    let at = At { venue: Some(&venue.0), coin: None };
    gross.is_some_and(|(side, _)| side == super::types::Side::Buy)
        && crate::settings::evm_profiles::profile(&venue.0).is_some()
        && (core.inner.deps.settings.venue_tips(&venue.0).is_some()
            || core.inner.deps.settings.decimal("send.buy_tip_share_pct", at).is_ok())
}

pub(super) fn admitted(
    core: &Core,
    venue: &VenueId,
    direction: &Direction,
    invested: Decimal,
    net: Decimal,
    at: DateTime<Utc>,
    gross: Option<(super::types::Side, Decimal)>,
) -> Option<ProfitBudget> {
    if !(core.inner.deps.settings.matrix_tips_enabled() || buy_share(core, venue, gross))
        || net <= Decimal::ZERO
        || super::trade_ops::kind(core, venue).ok()? != VenueKind::Dex
    {
        return None;
    }
    let store = &core.inner.deps.settings;
    let (abs, pct) = super::venue_dir::thresholds_dir(core, direction).ok()?;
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
    let mut best = None;
    let mut best_capacity = Decimal::ZERO;
    // Решение 530: книги бирж в валюте сети площадки DEX (раньше — зашитый USDT).
    let cash = super::net_cash::of_venue(core, venue).ok()?;
    // Решение 770: и книги других валют биржи — через K (gas_cash.rs); списков валют нет — как раньше.
    let unit = super::cash_rate::unit(core, &cash, false);
    let books = core.cex_ids().into_iter().flat_map(|cex| {
        let pairs = super::gas_cash::of(core, &cex, &cash, unit.as_ref());
        pairs.into_iter().map(move |(pair, k)| (cex.clone(), pair, k))
    });
    for (cex, pair, k) in books {
        let Some(ttl) = limit("venue.book_stale_ms", &cex) else {
            continue;
        };
        let market = crate::market_rd!(core.inner.market);
        let Some(book) = super::ask::own_book(&market, &cex, &ticker, &pair) else {
            continue;
        };
        let Some(expires) = ProfitBudget::deadline(book.at(), ttl) else {
            continue;
        };
        let Some(level) = book
            .rows(super::types::Side::Buy)
            .first()
            .filter(|a| a.price > Decimal::ZERO && a.qty > Decimal::ZERO)
        else {
            continue;
        };
        let Some(price) = level.price.checked_mul(k) else {
            continue;
        };
        let Some(capacity) = level.qty.checked_mul(price) else {
            continue;
        };
        if capacity <= best_capacity {
            continue;
        }
        best_capacity = capacity;
        best = Some(ProfitBudget {
            profit_usdt: net,
            min_usdt: min,
            planned_gross: gross.map(|(side, value)| {
                use crate::gateway::tip_budget::Gross;
                if side == super::types::Side::Buy {
                    Gross::Buy {
                        cost: value,
                        min_pct: pct,
                    }
                } else {
                    Gross::Sell { proceeds: value }
                }
            }),
            native_usdt: Some(price),
            rate_capacity_usdt: Some(capacity),
            expires: expires.min(swap_expires),
        });
        if capacity >= net {
            break;
        }
    }
    best
}
