//! Commit the cancellation hash before dispatch so a restart can account for the winning nonce.
use super::super::super::ctx::Ctx;
use super::{
    Manifest,
    store::{body, key, write},
};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use alloy_primitives::B256;
use rusqlite::Connection;
const CANCELS: &str = "channel_swap_cancels";

fn read_cancels(c: &Connection, id: &str) -> rusqlite::Result<Vec<B256>> {
    body(c, CANCELS, id)?
        .map(|s| {
            serde_json::from_str(&s).map_err(|e| {
                rusqlite::Error::FromSqlConversionFailure(
                    0,
                    rusqlite::types::Type::Text,
                    Box::new(e),
                )
            })
        })
        .transpose()
        .map(Option::unwrap_or_default)
}

pub async fn before_cancel(ctx: &Ctx, m: &Manifest, hash: B256) -> GatewayResult<()> {
    let id = key(m.chain_id, &ctx.venue().0, m.root);
    ctx.journal
        .db()
        .ledger()
        .write(move |c| {
            let tx = c.transaction()?;
            let mut hashes = read_cancels(&tx, &id)?;
            if !hashes.contains(&hash) {
                hashes.push(hash);
                let data = serde_json::to_string(&hashes)
                    .map_err(|e| rusqlite::Error::ToSqlConversionFailure(Box::new(e)))?;
                write(&tx, CANCELS, &id, data)?;
            }
            tx.commit()
        })
        .await
        .map_err(|e| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                format!("persist cancellation: {e}"),
            )
        })
}

pub async fn cancels(ctx: &Ctx, m: &Manifest) -> GatewayResult<Vec<B256>> {
    let id = key(m.chain_id, &ctx.venue().0, m.root);
    ctx.journal
        .db()
        .ledger()
        .read(move |c| read_cancels(c, &id))
        .await
        .map_err(|e| {
            ctx.err(
                ErrorCode::OutcomeUnknown,
                format!("read cancellations: {e}"),
            )
        })
}
