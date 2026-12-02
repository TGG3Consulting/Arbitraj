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
    use crate::core::{
        fills, gas_ticker,
        types::{Cost, CostKind},
    };
    let amount = charge.gas + charge.tip;
    let Ok(ticker) = gas_ticker::at(&core.inner.deps.settings, &charge.venue) else {
        return false;
    };
    let rate = if amount.is_zero() {
        rust_decimal::Decimal::ONE
    } else {
        let cost = Cost::new(CostKind::ChannelTip, amount, ticker, false);
        let Ok(usd) = fills::usdt(core, &charge.venue, "", rust_decimal::Decimal::ONE, &cost).await
        else {
            return false;
        };
        let Some(rate) = usd
            .checked_div(amount)
            .filter(|v| *v > rust_decimal::Decimal::ZERO)
        else {
            return false;
        };
        rate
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
