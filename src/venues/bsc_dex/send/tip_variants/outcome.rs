//! Final native costs from the one included transaction. Store before releasing its wallet reservation.
//! The ledger binds this record to the request by manifest root and generation.
use super::super::super::ctx::Ctx;
use super::super::receipt::Receipt;
use super::{
    Manifest,
    store::{body, key, write},
};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use alloy_primitives::{B256, U64};
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
pub(super) const KIND: &str = "channel_swap_cost_fact";

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct CostFact {
    pub included_hash: B256,
    pub block: u64,
    pub block_hash: B256,
    pub success: bool,
    pub cancelled: bool,
    /// Actual gas for this hash, inclusive of an internal payment when present.
    pub gas_native: Decimal,
    pub tip_native: Decimal,
}

/// Only a canonical transaction at the wallet's configured confirmation depth may
/// finalize a nonce. A replaceable head receipt must not poison durable resolution.
pub(in crate::venues::bsc_dex) async fn record_canonical(
    ctx: &Ctx,
    m: &Manifest,
    r: &Receipt,
    cancel: Option<B256>,
) -> GatewayResult<()> {
    let hash = r.transaction_hash.ok_or_else(|| {
        ctx.err(
            ErrorCode::OutcomeUnknown,
            "missing included transaction hash",
        )
    })?;
    super::super::canonical_receipt::verify(ctx, hash, r).await?;
    record(ctx, m, r, cancel).await
}

pub async fn record(
    ctx: &Ctx,
    m: &Manifest,
    r: &Receipt,
    cancel: Option<B256>,
) -> GatewayResult<()> {
    let missing = |message: &str| ctx.err(ErrorCode::OutcomeUnknown, message);
    let hash = r
        .transaction_hash
        .ok_or_else(|| missing("missing transaction hash in cost receipt"))?;
    let tip = match cancel {
        None => {
            m.payment(r)
                .map_err(|why| ctx.err(ErrorCode::OutcomeUnknown, why))?
                .1
        }
        Some(h)
            if h == hash
                && r.status <= U64::from(1u8)
                && super::cancels(ctx, m).await?.contains(&h) =>
        {
            None
        }
        _ => {
            return Err(missing(
                "unregistered cancellation or wrong cancellation receipt",
            ));
        }
    };
    let fact = CostFact {
        included_hash: hash,
        block: r.block_number.to(),
        block_hash: r
            .block_hash
            .ok_or_else(|| missing("missing block hash in cost receipt"))?,
        success: r.status == U64::from(1u8),
        cancelled: cancel.is_some(),
        gas_native: r
            .gas_bnb()
            .ok_or_else(|| missing("gas in cost receipt exceeds Decimal"))?,
        tip_native: tip.unwrap_or_default(),
    };
    let venue = ctx.venue().0;
    let key = key(m.chain_id, &venue, m.root);
    let id = format!("{key}@{}", m.generation);
    let generation = m.generation;
    let nonce_owner = format!("{}/{:#x}/{}", m.chain_id, m.wallet, m.nonce);
    let data =
        serde_json::to_string(&fact).map_err(|e| ctx.err(ErrorCode::Internal, e.to_string()))?;
    let unchanged = ctx
        .journal
        .db()
        .ledger()
        .write(move |c| {
            let tx = c.transaction()?;
            if body(&tx, super::store::OWNER, &nonce_owner)?.as_deref() != Some(id.as_str()) {
                return Ok(false);
            }
            if let Some(saved) = body(&tx, KIND, &id)? {
                return Ok(saved == data);
            }
            super::store::index_inline(&tx, &key, &venue, generation)?;
            let json = body(&tx, super::store::PROOF, &key)?
                .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
            let proof: super::TradeProof = serde_json::from_str(&json).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })?;
            if let Some(rate) = proof.native_usdt {
                let pending = crate::core::channel_cost_recovery::Charge {
                    deal: proof.request.deal_id,
                    venue: proof.request.venue,
                    account: proof.account,
                    asset: proof.request.asset,
                    hash: fact.included_hash,
                    gas: fact.gas_native,
                    tip: fact.tip_native,
                    rate,
                    separate: false,
                };
                let data = serde_json::to_string(&pending)
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
                write(&tx, crate::core::channel_cost_recovery::PENDING, &id, data)?;
            }
            write(&tx, KIND, &id, data)?;
            tx.commit()?;
            Ok(true)
        })
        .await
        .map_err(|e| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                format!("persist actual swap costs: {e}"),
            )
        })?;
    if !unchanged {
        return Err(missing(
            "confirmed cost receipt conflicts with the stored block or winning hash",
        ));
    }
    Ok(())
}

pub async fn recorded(ctx: &Ctx, m: &Manifest) -> GatewayResult<Option<CostFact>> {
    let id = format!(
        "{}@{}",
        key(m.chain_id, &ctx.venue().0, m.root),
        m.generation
    );
    ctx.journal
        .db()
        .ledger()
        .read(move |c| {
            body(c, KIND, &id)?
                .map(|data| {
                    serde_json::from_str(&data).map_err(|e| {
                        rusqlite::Error::FromSqlConversionFailure(
                            0,
                            rusqlite::types::Type::Text,
                            Box::new(e),
                        )
                    })
                })
                .transpose()
        })
        .await
        .map_err(|e| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                format!("read confirmed swap costs: {e}"),
            )
        })
}
