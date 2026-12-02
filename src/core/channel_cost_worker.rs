//! Serialize the receipt and the card in the existing ledger writer. Old in-flight snapshots
//! of corrected cards are merged in that same writer, in either queue order.
use super::{Charge, Core, Deal, PENDING, merge, posting};
use crate::core::{engine::lk, ledger};
use rusqlite::{OptionalExtension, params};
use std::{
    collections::HashSet,
    sync::{
        Arc, LazyLock, RwLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
static HAS_WATCH: AtomicBool = AtomicBool::new(false);
static WATCH: LazyLock<RwLock<HashSet<String>>> = LazyLock::new(Default::default);
pub(in crate::core) fn watch(id: &str) {
    WATCH
        .write()
        .unwrap_or_else(|e| e.into_inner())
        .insert(id.to_owned());
    HAS_WATCH.store(true, Ordering::Release);
}
pub(super) fn parse<T: serde::de::DeserializeOwned>(s: &str) -> rusqlite::Result<T> {
    serde_json::from_str(s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}
fn encode<T: serde::Serialize>(x: &T) -> rusqlite::Result<String> {
    serde_json::to_string(x).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}
fn saved(c: &rusqlite::Connection, id: &str) -> rusqlite::Result<Option<Deal>> {
    c.query_row(
        "SELECT body FROM core_state WHERE kind=?1 AND id=?2",
        params![ledger::KIND, id],
        |r| r.get::<_, String>(0),
    )
    .optional()?
    .map(|s| parse(&s))
    .transpose()
}
pub(in crate::core) fn protect(
    c: &rusqlite::Connection,
    kind: &str,
    id: &str,
    body: String,
) -> rusqlite::Result<String> {
    if kind != ledger::KIND
        || !HAS_WATCH.load(Ordering::Acquire)
        || !WATCH.read().unwrap_or_else(|e| e.into_inner()).contains(id)
    {
        return Ok(body);
    }
    if let Some(old) = saved(c, id)? {
        let mut incoming: Deal = parse(&body)?;
        if merge(&mut incoming, &old) {
            return encode(&incoming);
        }
    }
    Ok(body)
}
fn apply(c: &mut rusqlite::Connection, key: &str) -> rusqlite::Result<Option<Deal>> {
    let tx = c.transaction()?;
    let raw = tx
        .query_row(
            "SELECT body FROM core_state WHERE kind=?1 AND id=?2",
            params![PENDING, key],
            |r| r.get::<_, String>(0),
        )
        .optional()?;
    let Some(raw) = raw else {
        return Ok(None);
    };
    let charge: Charge = parse(&raw)?;
    let Some(mut d) = saved(&tx, &charge.deal)? else {
        return Ok(None);
    };
    if let Some(prior) = d
        .channel_costs
        .as_ref()
        .and_then(|a| a.recovered.get(&charge.hash))
    {
        if prior.receipt != charge {
            return Err(rusqlite::Error::InvalidQuery);
        }
        // Its original card and daily outbox were committed atomically. Replaying tomorrow
        // must not create another day adjustment after the first outbox was consumed.
        tx.execute(
            "DELETE FROM core_state WHERE kind=?1 AND id=?2",
            params![PENDING, key],
        )?;
        tx.commit()?;
        return Ok(None);
    }
    let Some(p) = posting(&mut d, &charge) else {
        return Ok(None);
    };
    if p.gas_usdt.is_zero() && p.tip_usdt.is_zero() {
        tx.execute(
            "DELETE FROM core_state WHERE kind=?1 AND id=?2",
            params![PENDING, key],
        )?;
        tx.commit()?;
        return Ok(None);
    }
    watch(&d.id);
    tx.execute(
        "UPDATE core_state SET body=?1,updated_at=?2 WHERE kind=?3 AND id=?4",
        params![
            encode(&d)?,
            chrono::Utc::now().to_rfc3339(),
            ledger::KIND,
            d.id
        ],
    )?;
    tx.execute("INSERT INTO core_state (kind,id,body,updated_at) VALUES('channel_cost_day_pending',?1,?2,?3) ON CONFLICT(kind,id) DO NOTHING",params![key,encode(&p)?,chrono::Utc::now().to_rfc3339()])?;
    tx.execute(
        "DELETE FROM core_state WHERE kind=?1 AND id=?2",
        params![PENDING, key],
    )?;
    tx.commit()?;
    Ok(Some(d))
}
/// A legacy fixed payment has no decision-time FX quote in its old settings.
/// Pin the first verifiable USDT valuation of both confirmed amounts, off the swap path.
async fn pin_rate(core: &Core, id: &str, charge: &Charge) -> bool {
    let historical = lk(&core.inner.deals)
        .get(&charge.deal)
        .and_then(|d| super::rate_for(d, charge.hash));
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
    use crate::settings::{evm_profiles::LEDGER_QUOTE, read::At};
    use rust_decimal::Decimal;
    let amount = charge.gas.checked_add(charge.tip)?;
    if amount.is_zero() {
        return Some(Decimal::ONE);
    }
    let gas = crate::core::gas_ticker::at(&core.inner.deps.settings, &charge.venue).ok()?;
    for venue in core.cex_ids() {
        if crate::core::balance_sell_check::quote_of(core, &venue)
            .ok()
            .as_deref()
            != Some(LEDGER_QUOTE)
        {
            continue;
        }
        let Ok(ms) = core.inner.deps.settings.integer(
            "venue.book_stale_ms",
            At {
                venue: Some(&venue.0),
                coin: None,
            },
        ) else {
            continue;
        };
        let market = crate::core::engine::rd(&core.inner.market);
        let Some(book) = market.book(&venue, &gas) else {
            continue;
        };
        if ProfitBudget::deadline(book.received_at, ms).is_none() {
            continue;
        }
        let mut left = amount;
        let mut total = Decimal::ZERO;
        for ask in &book.asks {
            if ask.price <= Decimal::ZERO || ask.qty <= Decimal::ZERO {
                break;
            }
            let qty = left.min(ask.qty);
            total = total.checked_add(qty.checked_mul(ask.price)?)?;
            left -= qty;
            if left.is_zero() {
                return total.checked_div(amount);
            }
        }
    }
    None
}
pub(in crate::core) fn start(core: &Core) {
    let weak = Arc::downgrade(&core.inner);
    tokio::spawn(async move {
        let mut cursor = String::new();
        loop {
            let Some(inner) = weak.upgrade() else {
                break;
            };
            let core = Core { inner };
            let from = cursor.clone();
            let rows = core
                .inner
                .deps
                .db
                .ledger()
                .read(move |conn| {
                    let mut st = conn.prepare(
                        "SELECT id,body FROM core_state WHERE kind=?1 AND id>?2 ORDER BY id LIMIT 32",
                    )?;
                    st.query_map(params![PENDING, from], |r| Ok((r.get::<_,String>(0)?,parse::<Charge>(&r.get::<_,String>(1)?)?)))?
                        .collect::<rusqlite::Result<Vec<_>>>()
                })
                .await;
            match rows {
                Ok(rows) => {
                    let full = rows.len() == 32;
                    for (id, charge) in rows {
                        cursor = id.clone();
                        if charge.separate
                            && charge.rate.is_zero()
                            && !pin_rate(&core, &id, &charge).await
                        {
                            continue;
                        }
                        match core
                            .inner
                            .deps
                            .db
                            .ledger()
                            .write(move |c| apply(c, &id))
                            .await
                        {
                            Ok(Some(corrected)) => {
                                if let Some(d) = lk(&core.inner.deals).get_mut(&corrected.id) {
                                    merge(d, &corrected);
                                }
                            }
                            Ok(None) => (),
                            Err(error) => tracing::warn!(%error,"channel receipt posting deferred"),
                        }
                    }
                    if !full {
                        cursor.clear();
                    }
                }
                Err(error) => tracing::warn!(%error,"channel receipt queue unavailable"),
            }
            if let Err(error) = super::day::drain(&core).await {
                tracing::warn!(%error,"channel receipt daily posting deferred");
            }
            drop(core);
            tokio::time::sleep(Duration::from_secs(if cursor.is_empty() { 10 } else { 1 })).await;
        }
    });
}

#[cfg(test)]
#[path = "channel_cost_tests.rs"]
mod tests;
