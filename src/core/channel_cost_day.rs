//! Post the same receipt in daily risk totals exactly once. The day's marker and
//! removal of its outbox row share the durable daily_result transaction.
use super::{Core, Posting, worker::parse};
use crate::core::{
    daily::{Book, today_book},
    daily_commit, daily_venue,
    engine::lk,
};

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::core) struct DayCost {
    pair: String,
    deal: String,
    delta: Decimal,
    prior: Option<Decimal>,
}
fn apply(book: &mut Book, id: &str, entry: &DayCost, today: chrono::NaiveDate) {
    if book.channel_cost_entries.contains_key(id) {
        return;
    }
    let mut add_final = entry.prior.is_none();
    if let Some(prior) = entry.prior
        && let Some((amount, day)) = book.provisional.get_mut(&entry.deal)
        && *amount == prior
    {
        *amount += entry.delta;
        add_final = *day != today;
    }
    if add_final {
        book.final_usd += entry.delta;
        daily_venue::add_final(book, &entry.pair, entry.delta);
    }
    book.channel_cost_entries
        .insert(id.to_owned(), entry.clone());
}
pub(super) async fn drain(core: &Core) -> Result<(), crate::storage::db::DbError> {
    let pending=core.inner.deps.db.ledger().read(|c|{
        let mut st=c.prepare("SELECT id,body FROM core_state WHERE kind='channel_cost_day_pending' ORDER BY id LIMIT 32")?;
        st.query_map([],|r|Ok((r.get::<_,String>(0)?,parse::<Posting>(&r.get::<_,String>(1)?)?)))?.collect::<rusqlite::Result<Vec<_>>>()
    }).await?;
    for (id, p) in pending {
        post(core, id, p).await;
    }
    Ok(())
}
async fn post(core: &Core, id: String, p: Posting) {
    let receipt_lock = core.inner.channel_day.write().await;
    let Some(d) = lk(&core.inner.deals).get(&p.receipt.deal).cloned() else {
        return;
    };
    let p = d
        .channel_costs
        .as_ref()
        .and_then(|a| a.recovered.get(&p.receipt.hash))
        .unwrap_or(&p);
    let (today, mut b) = today_book(core);
    let entry = DayCost {
        pair: daily_venue::of_deal(core, &b, &d),
        deal: d.id.clone(),
        delta: -(p.gas_usdt + p.tip_usdt),
        prior: p.baseline,
    };
    apply(&mut b, &id, &entry, today);
    b.channel_outbox = Some(id);
    let trip = daily_commit::commit(core, today, b).await;
    drop(receipt_lock);
    daily_commit::announce(core, &trip).await;
}
#[cfg(test)]
#[path = "../../tests/channel_cost_cases/day.rs"]
mod tests;
