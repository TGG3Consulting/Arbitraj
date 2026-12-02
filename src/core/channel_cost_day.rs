//! Post the same receipt in daily risk totals exactly once. The day's marker and
//! removal of its outbox row share the durable daily_result transaction.
use super::{Core, Posting, worker::parse};
use crate::core::{
    daily::{Book, today_book},
    daily_commit, daily_venue,
    engine::lk,
};
use rusqlite::OptionalExtension;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicBool, Ordering},
};
static ACTIVE: AtomicBool = AtomicBool::new(false);
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::core) struct DayCost {
    pair: String,
    deal: String,
    delta: Decimal,
    prior: Option<Decimal>,
}
fn apply(book: &mut Book, id: &str, entry: &DayCost) {
    if book.channel_cost_entries.contains_key(id) {
        return;
    }
    if let Some(prior) = entry.prior {
        if let Some((amount, _)) = book.provisional.get_mut(&entry.deal)
            && *amount == prior
        {
            *amount += entry.delta;
        }
    } else {
        book.final_usd += entry.delta;
        daily_venue::add_final(book, &entry.pair, entry.delta);
    }
    book.channel_cost_entries
        .insert(id.to_owned(), entry.clone());
}
pub(in crate::core) fn carry_day(book: &mut Book, existing: &BTreeMap<String, DayCost>) {
    if !existing.is_empty() {
        ACTIVE.store(true, Ordering::Release);
    }
    for (id, entry) in existing {
        apply(book, id, entry);
    }
}
pub(in crate::core) fn protect_day(
    c: &rusqlite::Connection,
    day: &str,
    body: String,
) -> rusqlite::Result<String> {
    if !ACTIVE.load(Ordering::Acquire) {
        return Ok(body);
    }
    let old = c
        .query_row("SELECT body FROM daily_result WHERE day=?1", [day], |r| {
            r.get::<_, String>(0)
        })
        .optional()?;
    let Some(old) = old else {
        return Ok(body);
    };
    let old: Book = parse(&old)?;
    if old.channel_cost_entries.is_empty() {
        return Ok(body);
    }
    let mut b: Book = parse(&body)?;
    if old
        .channel_cost_entries
        .keys()
        .all(|k| b.channel_cost_entries.contains_key(k))
    {
        return Ok(body);
    }
    carry_day(&mut b, &old.channel_cost_entries);
    serde_json::to_string(&b).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}
pub(super) async fn drain(core: &Core) -> Result<(), crate::storage::db::DbError> {
    let pending=core.inner.deps.db.ledger().read(|c|{
        let mut st=c.prepare("SELECT id,body FROM core_state WHERE kind='channel_cost_day_pending' ORDER BY id LIMIT 32")?;
        st.query_map([],|r|Ok((r.get::<_,String>(0)?,parse::<Posting>(&r.get::<_,String>(1)?)?)))?.collect::<rusqlite::Result<Vec<_>>>()
    }).await?;
    for (id, p) in pending {
        let Some(d) = lk(&core.inner.deals).get(&p.receipt.deal).cloned() else {
            continue;
        };
        let (today, mut b) = today_book(core);
        let entry = DayCost {
            pair: daily_venue::of_deal(core, &b, &d),
            deal: d.id.clone(),
            delta: -(p.gas_usdt + p.tip_usdt),
            prior: p.baseline,
        };
        ACTIVE.store(true, Ordering::Release);
        apply(&mut b, &id, &entry);
        b.channel_outbox = Some(id);
        let trip = daily_commit::commit(core, today, b).await;
        daily_commit::announce(core, &trip).await;
    }
    Ok(())
}
