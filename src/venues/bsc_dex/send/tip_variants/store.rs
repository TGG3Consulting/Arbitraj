//! Before dispatch, register the bare hash, parsing context, and each signed replacement in the ledger.
//! Recovery resolves any registered hash to the same immutable trade.
use super::super::super::{ctx::Ctx, exec::chain_tx};
use super::super::track::Tracked;
use super::{Manifest, TRADE, TradeProof, Variant};
use crate::{
    core::types::{SendMethod, TxOutcome},
    gateway::errors::{ErrorCode, GatewayResult},
};
use alloy_primitives::{Address, B256};
use rusqlite::{Connection, OptionalExtension, params};
const KIND: &str = "channel_swap_manifest";
const PROOF: &str = "channel_swap_proof";
const ALIAS: &str = "channel_swap_alias";

pub(super) fn key(chain: u64, venue: &str, hash: B256) -> String {
    format!("{chain}/{venue}/{hash:#x}")
}

pub(super) fn body(c: &Connection, kind: &str, id: &str) -> rusqlite::Result<Option<String>> {
    c.query_row(
        "SELECT body FROM core_state WHERE kind=?1 AND id=?2",
        params![kind, id],
        |r| r.get(0),
    )
    .optional()
}

pub(super) fn write(c: &Connection, kind: &str, id: &str, data: String) -> rusqlite::Result<()> {
    c.execute("INSERT INTO core_state(kind,id,body,updated_at) VALUES(?1,?2,?3,strftime('%Y-%m-%dT%H:%M:%fZ','now')) ON CONFLICT(kind,id) DO UPDATE SET body=excluded.body, updated_at=excluded.updated_at",params![kind,id,data])?;
    Ok(())
}

fn encode(v: &Manifest) -> rusqlite::Result<String> {
    serde_json::to_string(v).map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))
}

fn decode(data: String) -> rusqlite::Result<Manifest> {
    serde_json::from_str(&data).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(0, rusqlite::types::Type::Text, Box::new(e))
    })
}

pub async fn begin(ctx: &Ctx, root: B256, wallet: Address, nonce: u64) -> GatewayResult<Manifest> {
    let chain_id = ctx
        .chain_id()
        .ok_or_else(|| ctx.err(ErrorCode::NotConfigured, "missing chain id"))?;
    let id = key(chain_id, &ctx.venue().0, root);
    let mut proof = TRADE.try_with(Clone::clone).map_err(|_| {
        ctx.err(
            ErrorCode::NotConfigured,
            "signed swap variants: no bound trade or parsing context",
        )
    })?;
    if proof.parse.wallet != Some(wallet)
        || proof.request.deal_id.is_empty()
        || proof.request.venue != ctx.venue()
    {
        return Err(ctx.err(
            ErrorCode::NotConfigured,
            "signed swap variants: deal or wallet mismatch",
        ));
    }
    proof.parse.chain = Some(chain_tx::chain_tx(
        root,
        nonce,
        vec![],
        SendMethod::Bundle,
        &Tracked::bare(TxOutcome::Pending, None),
        None,
    ));
    let proof_body =
        serde_json::to_string(&proof).map_err(|e| ctx.err(ErrorCode::Internal, e.to_string()))?;
    ctx.journal
        .db()
        .ledger()
        .write(move |c| {
            let tx = c.transaction()?;
            let m = if let Some(data) = body(&tx, KIND, &id)? {
                let old = decode(data)?;
                if (old.root, old.chain_id, old.wallet, old.nonce)
                    != (root, chain_id, wallet, nonce)
                {
                    return Err(rusqlite::Error::InvalidQuery);
                }
                old
            } else {
                let m = Manifest {
                    root,
                    wallet,
                    nonce,
                    chain_id,
                    variants: vec![],
                };
                write(&tx, KIND, &id, encode(&m)?)?;
                m
            };
            if let Some(old) = body(&tx, PROOF, &id)? {
                if old != proof_body {
                    return Err(rusqlite::Error::InvalidQuery);
                }
            } else {
                write(&tx, PROOF, &id, proof_body)?;
            }
            tx.commit()?;
            Ok(m)
        })
        .await
        .map_err(|e| ctx.err(ErrorCode::OutcomeUnknown, format!("swap manifest: {e}")))
}

pub async fn append(ctx: &Ctx, manifest: &Manifest, v: &Variant) -> GatewayResult<()> {
    let venue = ctx.venue().0;
    let id = key(manifest.chain_id, &venue, manifest.root);
    let alias = key(manifest.chain_id, &venue, v.hash);
    let v = v.clone();
    ctx.journal
        .db()
        .ledger()
        .write(move |c| {
            let tx = c.transaction()?;
            let mut m = decode(body(&tx, KIND, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?)?;
            if v.hash == m.root
                || v.value.is_zero()
                || v.payee == Address::ZERO
                || v.executor == Address::ZERO
                || m.variants.iter().any(|old| {
                    old.hash == v.hash
                        && (old.executor, old.payee, old.value) != (v.executor, v.payee, v.value)
                })
                || body(&tx, ALIAS, &alias)?.is_some_and(|root| root != id)
            {
                return Err(rusqlite::Error::InvalidQuery);
            }
            m.remember(v);
            write(&tx, KIND, &id, encode(&m)?)?;
            write(&tx, ALIAS, &alias, id)?;
            tx.commit()
        })
        .await
        .map_err(|e| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                format!("signed swap variant: {e}"),
            )
        })
}

pub async fn load(ctx: &Ctx, hash: B256) -> GatewayResult<Option<Manifest>> {
    let Some(chain) = ctx.chain_id() else {
        return Ok(None);
    };
    let id = key(chain, &ctx.venue().0, hash);
    ctx.journal
        .db()
        .ledger()
        .read(move |c| {
            let root = body(c, ALIAS, &id)?.unwrap_or(id);
            body(c, KIND, &root)?.map(decode).transpose()
        })
        .await
        .map_err(|e| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                format!("read signed swap variants: {e}"),
            )
        })
}

pub async fn proof(ctx: &Ctx, m: &Manifest) -> GatewayResult<TradeProof> {
    let id = key(m.chain_id, &ctx.venue().0, m.root);
    ctx.journal
        .db()
        .ledger()
        .read(move |c| {
            let entry = body(c, PROOF, &id)?.ok_or(rusqlite::Error::QueryReturnedNoRows)?;
            serde_json::from_str(&entry).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })
        })
        .await
        .map_err(|e| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                format!("signed swap context: {e}"),
            )
        })
}
