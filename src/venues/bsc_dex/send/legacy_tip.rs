//! Recovery for the historical fixed payment at swap nonce + 1. Only public signed
//! commitments are persisted. A swap receipt never establishes this payment.
use super::super::{ctx::Ctx, node::rpc, num};
use super::{canonical_receipt, receipt};
use crate::{
    core::{
        channel_cost_recovery::{Charge, PENDING},
        types::{Asset, TradeRequest, VenueId},
    },
    gateway::errors::{ErrorCode, GatewayResult},
};
use alloy_primitives::{Address, B256, Bytes, U64, U256};
use rusqlite::{OptionalExtension, params};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;

const SUPERSEDED: &str = "fixed_channel_tip_superseded";
const CONFIRMED: &str = "fixed_channel_tip_confirmed";
const WAIT: &str = "fixed_channel_tip_receipt";
static NEW_INTENT: std::sync::LazyLock<tokio::sync::watch::Sender<()>> =
    std::sync::LazyLock::new(|| tokio::sync::watch::channel(()).0);
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Link {
    deal: String,
    asset: Asset,
    venue: VenueId,
}
tokio::task_local! { static TRADE: Link; }

pub(crate) async fn scope<T>(
    req: &TradeRequest,
    future: impl std::future::Future<Output = T>,
) -> T {
    let link = Link {
        deal: req.deal_id.clone(),
        asset: req.asset.clone(),
        venue: req.venue.clone(),
    };
    TRADE.scope(link, future).await
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
struct Intent {
    link: Link,
    chain: u64,
    account: Option<String>,
    swap: B256,
    hash: B256,
    #[serde(default)]
    start_block: u64,
    wallet: Address,
    nonce: u64,
    recipient: Address,
    value: U256,
}

fn db_err(ctx: &Ctx, e: impl std::fmt::Display) -> crate::gateway::errors::GatewayError {
    ctx.err(
        ErrorCode::Internal,
        format!("fixed tip receipt journal: {e}"),
    )
}
fn encode<T: Serialize>(x: &T) -> rusqlite::Result<String> {
    serde_json::to_string(x).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}
fn decode<T: serde::de::DeserializeOwned>(s: &str) -> rusqlite::Result<T> {
    serde_json::from_str(s).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}
fn key(i: &Intent) -> String {
    format!("{}/{}/{:#x}", i.chain, i.link.venue.0, i.hash)
}
// A later attempt can see a newer head; signed terms and trade identity stay identical.
fn same_intent(mut old: Intent, current: &Intent) -> bool {
    old.start_block = current.start_block;
    old == *current
}
fn register(c: &mut rusqlite::Connection, i: &Intent) -> rusqlite::Result<()> {
    let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    register_in(&tx, i)?;
    tx.commit()
}
fn register_in(c: &rusqlite::Connection, i: &Intent) -> rusqlite::Result<()> {
    if let Some(raw) = c
        .query_row(
            "SELECT body FROM core_state WHERE kind=?1 AND id=?2",
            params![SUPERSEDED, key(i)],
            |r| r.get::<_, String>(0),
        )
        .optional()?
    {
        let (old, _): (Intent, superseded::Evidence) = decode(&raw)?;
        return if same_intent(old, i) {
            Ok(())
        } else {
            Err(rusqlite::Error::InvalidQuery)
        };
    }
    let prior: Option<String> = c
        .query_row(
            "SELECT body FROM core_state WHERE kind=?1 AND id=?2",
            params![CONFIRMED, key(i)],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(prior) = prior {
        let (old, _): (Intent, Charge) = decode(&prior)?;
        return if same_intent(old, i) {
            Ok(())
        } else {
            Err(rusqlite::Error::InvalidQuery)
        };
    }
    let data = encode(i)?;
    let inserted = c.execute(
        "INSERT OR IGNORE INTO core_state(kind,id,body,updated_at) VALUES(?1,?2,?3,?4)",
        params![WAIT, key(i), data, chrono::Utc::now().to_rfc3339()],
    )?;
    if inserted == 0 {
        let old: String = c.query_row(
            "SELECT body FROM core_state WHERE kind=?1 AND id=?2",
            params![WAIT, key(i)],
            |r| r.get(0),
        )?;
        if !same_intent(decode(&old)?, i) {
            return Err(rusqlite::Error::InvalidQuery);
        }
    }
    Ok(())
}

/// Called after signing, before any channel POST; sends without a fixed tip do not touch storage.
pub(crate) async fn remember(
    ctx: &Ctx,
    (swap, hash, start_block): (B256, B256, u64),
    wallet: Address,
    nonce: u64,
    recipient: Address,
    value: U256,
) -> GatewayResult<()> {
    let Ok(link) = TRADE.try_with(Clone::clone) else {
        return Ok(());
    };
    if link.deal.is_empty() || link.venue != ctx.venue() {
        return Err(db_err(ctx, "unbound deal"));
    }
    let i = Intent {
        link,
        chain: ctx.chain_id().ok_or_else(|| db_err(ctx, "unknown chain"))?,
        account: ctx.account.clone(),
        start_block,
        swap,
        hash,
        wallet,
        nonce,
        recipient,
        value,
    };
    ctx.journal
        .db()
        .ledger()
        .write(move |c| register(c, &i))
        .await
        .map_err(|e| db_err(ctx, e))?;
    NEW_INTENT.send_replace(());
    Ok(())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Transfer {
    hash: B256,
    from: Address,
    to: Option<Address>,
    nonce: U64,
    value: U256,
    input: Bytes,
    block_hash: Option<B256>,
    block_number: Option<U64>,
    transaction_index: Option<U64>,
}
fn confirmed(i: &Intent, t: &Transfer, r: &receipt::Receipt) -> Option<Charge> {
    if t.hash != i.hash
        || r.transaction_hash != Some(i.hash)
        || t.from != i.wallet
        || t.to != Some(i.recipient)
        || t.nonce != U64::from(i.nonce)
        || t.value != i.value
        || !t.input.is_empty()
        || r.block_hash.is_none()
        || t.block_hash != r.block_hash
        || t.block_number != Some(r.block_number)
        || r.transaction_index.is_none()
        || t.transaction_index != r.transaction_index
    {
        return None;
    }
    let tip = match r.status.to::<u64>() {
        0 => Decimal::ZERO,
        1 => num::to_decimal(i.value, num::BNB_DECIMALS)?,
        _ => return None,
    };
    Some(Charge {
        deal: i.link.deal.clone(),
        venue: i.link.venue.clone(),
        account: i.account.clone(),
        asset: i.link.asset.clone(),
        hash: i.hash,
        gas: r.gas_bnb()?,
        tip,
        rate: Decimal::ZERO,
        separate: true,
    })
}

fn publish(c: &mut rusqlite::Connection, i: &Intent, f: &Charge) -> rusqlite::Result<()> {
    let tx = c.transaction()?;
    let id = key(i);
    let raw: Option<String> = tx
        .query_row(
            "SELECT body FROM core_state WHERE kind=?1 AND id=?2",
            params![WAIT, id],
            |r| r.get(0),
        )
        .optional()?;
    let Some(raw) = raw else {
        return Ok(());
    };
    if decode::<Intent>(&raw)? != *i {
        return Err(rusqlite::Error::InvalidQuery);
    }
    tx.execute(
        "INSERT OR IGNORE INTO core_state(kind,id,body,updated_at) VALUES(?1,?2,?3,?4)",
        params![PENDING, id, encode(f)?, chrono::Utc::now().to_rfc3339()],
    )?;
    tx.execute(
        "INSERT INTO core_state(kind,id,body,updated_at) VALUES(?1,?2,?3,?4)",
        params![
            CONFIRMED,
            id,
            encode(&(i, f))?,
            chrono::Utc::now().to_rfc3339()
        ],
    )?;
    tx.execute(
        "DELETE FROM core_state WHERE kind=?1 AND id=?2",
        params![WAIT, id],
    )?;
    tx.commit()
}

mod superseded;
mod worker;
pub(crate) use worker::run;

#[cfg(test)]
mod tests;
