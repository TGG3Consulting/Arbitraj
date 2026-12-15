//! Exact ordinary router call saved during its existing simulation. The normal
//! sender independently verifies the latest nonce and every byte before POST.
use super::super::super::{ctx::Ctx, exec::chain_tx, send::track::Tracked};
use super::{Manifest, TradeProof, queue, store};
use crate::core::types::{SendMethod, TxOutcome};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use alloy_primitives::{Address, B256, U256};
use rusqlite::{Connection, params};
use serde::{Deserialize, Serialize};

pub(super) const KIND: &str = "channel_swap_preintent";

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Intent {
    pub chain: u64,
    pub wallet: Address,
    pub nonce: u64,
    pub venue: String,
    pub account: Option<String>,
    pub queue: String,
    pub start_block: u64,
    pub to: Address,
    pub value: U256,
    pub input_hash: B256,
    pub proof: TradeProof,
    /// Generation token for this writer. Not an on-chain transaction hash.
    pub anchor: B256,
}
impl Intent {
    fn key(&self) -> String {
        key(self.chain, self.wallet, self.nonce)
    }
}
fn key(chain: u64, wallet: Address, nonce: u64) -> String {
    format!("{chain}/{wallet:#x}/{nonce}")
}
fn db_error(ctx: &Ctx, error: impl std::fmt::Display) -> GatewayError {
    ctx.err(
        ErrorCode::OutcomeUnknown,
        format!("direct swap commitment: {error}"),
    )
}
pub async fn load(ctx: &Ctx, wallet: Address, nonce: u64) -> GatewayResult<Option<Intent>> {
    let id = key(crate::venues::bsc_dex::exec::ur_tip::PINNED_CHAIN, wallet, nonce);
    let body = ctx
        .journal
        .db()
        .wallet()
        .read(move |c| store::body(c, KIND, &id))
        .await
        .map_err(|e| db_error(ctx, e))?;
    body.map(|raw| serde_json::from_str(&raw).map_err(|e| db_error(ctx, e)))
        .transpose()
}
pub async fn reserve(ctx: &Ctx, intent: &Intent) -> GatewayResult<()> {
    let i = intent.clone();
    let id = i.key();
    let data = serde_json::to_string(&i).map_err(|e| db_error(ctx, e))?;
    let accepted = ctx
        .journal
        .db()
        .wallet()
        .write(move |c| {
            let tx = c.transaction()?;
            if store::body(&tx, KIND, &id)?.is_some()
                || store::body(&tx, store::OWNER, &id)?.is_some()
                || queue::reserve(&tx, &i.queue, i.anchor, i.nonce)?.is_some()
            {
                return Ok(false);
            }
            store::write(&tx, KIND, &id, data)?;
            tx.commit()?;
            Ok(true)
        })
        .await
        .map_err(|e| db_error(ctx, e))?;
    if accepted {
        Ok(())
    } else {
        Err(ctx.err(
            ErrorCode::NonceConflict,
            "wallet already owns a pending swap at this nonce",
        ))
    }
}

fn remove(c: &Connection, i: &Intent) -> rusqlite::Result<bool> {
    let id = i.key();
    let Some(row) = store::body(c, KIND, &id)? else {
        return Ok(false);
    };
    let saved: Intent = serde_json::from_str(&row).map_err(|_| rusqlite::Error::InvalidQuery)?;
    if saved.anchor != i.anchor {
        return Ok(false);
    }
    c.execute(
        "DELETE FROM core_state WHERE kind=?1 AND id=?2",
        params![KIND, id],
    )?;
    queue::release(c, &i.queue, i.anchor, i.nonce)?;
    Ok(true)
}
pub async fn release(ctx: &Ctx, intent: &Intent) -> GatewayResult<bool> {
    let i = intent.clone();
    ctx.journal
        .db()
        .wallet()
        .write(move |c| {
            let tx = c.transaction()?;
            let removed = remove(&tx, &i)?;
            tx.commit()?;
            Ok(removed)
        })
        .await
        .map_err(|e| db_error(ctx, e))
}

/// Promotion and queue relabeling take one transaction; on any conflict the
/// recoverable original intent stays in place.
pub async fn adopt_bare(ctx: &Ctx, intent: &Intent, root: B256) -> GatewayResult<Manifest> {
    adopt(ctx, intent, root, None, None).await
}
pub async fn adopt(
    ctx: &Ctx,
    intent: &Intent,
    root: B256,
    final_proof: Option<TradeProof>,
    signed: Option<super::InlineSnapshot>,
) -> GatewayResult<Manifest> {
    let i = intent.clone();
    let mut proof = final_proof.unwrap_or_else(|| i.proof.clone());
    proof.account.clone_from(&i.account);
    proof.parse.chain = Some(chain_tx::chain_tx(
        root,
        i.nonce,
        vec![],
        SendMethod::Bundle,
        &Tracked::bare(TxOutcome::Pending, None),
        None,
    ));
    let proof = serde_json::to_string(&proof).map_err(|e| db_error(ctx, e))?;
    let claimed = ctx
        .journal
        .db()
        .wallet()
        .write(move |c| {
            let tx = c.transaction()?;
            if !remove(&tx, &i)? {
                return Ok(None);
            }
            let id = store::key(i.chain, &i.venue, root);
            let m = Manifest {
                queue_key: Some(i.queue.clone()),
                ..Manifest::empty(root, i.wallet, i.nonce, i.chain)
            };
            match store::claim_in(&tx, &id, &i.key(), m, proof, &i.venue, Vec::new(), signed)? {
                store::Claim::New(m) => {
                    tx.commit()?;
                    Ok(Some(m))
                }
                _ => Ok(None),
            }
        })
        .await
        .map_err(|e| db_error(ctx, e))?;
    claimed.ok_or_else(|| db_error(ctx, "wallet or swap generation changed"))
}
