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
/// Use liquidity actually present in a fresh physical book. No gateway I/O or invented peg.
fn legacy_rate(core: &Core, charge: &Charge) -> Option<rust_decimal::Decimal> {
    let amount = charge.gas.checked_add(charge.tip)?;
    if amount.is_zero() {
        return Some(rust_decimal::Decimal::ONE);
    }
    let gas = crate::core::gas_ticker::at(&core.inner.deps.settings, &charge.venue).ok()?;
    // Решение 530: книги бирж — в валюте сети площадки DEX чаевых (раньше — зашитый USDT); решение 770 — и других валют, через K (gas_cash.rs).
    let cash = crate::core::net_cash::of_venue(core, &charge.venue).ok()?;
    crate::core::gas_cash::price(core, &gas, &cash, amount)
}
