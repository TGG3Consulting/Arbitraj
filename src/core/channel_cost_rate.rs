//! Valuation of an independently confirmed historical fixed transfer.
use super::{Charge, Core, PENDING, encode, parse};
use crate::core::engine::lk;
use rusqlite::{OptionalExtension, params};
/// A legacy fixed payment has no decision-time FX quote in its old settings.
/// Pin the first verifiable USDT valuation of both confirmed amounts, off the swap path.
pub(super) async fn pin_rate(core: &Core, id: &str, charge: &Charge) -> bool {
    let historical = lk(&core.inner.deals)
        .get(&charge.deal)
        .and_then(|d| crate::core::channel_cost_recovery::rate_for(d, charge.hash));
    let Some(rate) = historical.or_else(|| legacy_rate(core, charge)) else {
        return false;
    };
    let key = id.to_owned();
    core.inner
        .deps
        .db
        .ledger()
        .write(move |c| {
            let raw = c
                .query_row(
                    "SELECT body FROM core_state WHERE kind=?1 AND id=?2",
                    params![PENDING, key],
                    |r| r.get::<_, String>(0),
                )
                .optional()?;
            if let Some(raw) = raw {
                let mut charge: Charge = parse(&raw)?;
                if charge.separate && charge.rate.is_zero() {
                    charge.rate = rate;
                    c.execute(
                        "UPDATE core_state SET body=?1 WHERE kind=?2 AND id=?3",
                        params![encode(&charge)?, PENDING, key],
                    )?;
                }
            }
            Ok(())
        })
        .await
        .is_ok()
}
/// Use liquidity actually present in a fresh physical USDT book. No gateway I/O or invented peg.
fn legacy_rate(core: &Core, charge: &Charge) -> Option<rust_decimal::Decimal> {
    use crate::gateway::tip_budget::ProfitBudget;
    use crate::settings::read::At;
    use rust_decimal::Decimal;
    let amount = charge.gas.checked_add(charge.tip)?;
    if amount.is_zero() {
        return Some(Decimal::ONE);
    }
    let gas = crate::core::gas_ticker::at(&core.inner.deps.settings, &charge.venue).ok()?;
    // Решение 530: книги бирж в валюте сети площадки DEX чаевых (раньше — зашитый USDT).
    let cash = crate::core::net_cash::of_venue(core, &charge.venue).ok()?;
    // Решение 770: и книги других валют биржи — через K (gas_cash.rs); списков валют нет — как раньше.
    let unit = crate::core::cash_rate::unit(core, &cash, false);
    let books = core.cex_ids().into_iter().flat_map(|venue| {
        let pairs = crate::core::gas_cash::of(core, &venue, &cash, unit.as_ref());
        pairs.into_iter().map(move |(pair, k)| (venue.clone(), pair, k))
    });
    for (venue, pair, k) in books {
        let Ok(ms) = core.inner.deps.settings.integer(
            "venue.book_stale_ms",
            At {
                venue: Some(&venue.0),
                coin: None,
            },
        ) else {
            continue;
        };
        let market = crate::market_rd!(core.inner.market);
        let Some(book) = crate::core::ask::own_book(&market, &venue, &gas, &pair) else {
            continue;
        };
        if ProfitBudget::deadline(book.at(), ms).is_none() {
            continue;
        }
        let mut left = amount;
        let mut total = Decimal::ZERO;
        for ask in book.rows(crate::core::types::Side::Buy) {
            if ask.price <= Decimal::ZERO || ask.qty <= Decimal::ZERO {
                break;
            }
            let qty = left.min(ask.qty);
            total = total.checked_add(qty.checked_mul(ask.price)?)?;
            left -= qty;
            if left.is_zero() {
                return total.checked_mul(k)?.checked_div(amount);
            }
        }
    }
    None
}
