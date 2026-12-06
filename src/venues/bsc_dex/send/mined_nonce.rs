//! Locate an occupied nonce in the confirmed chain. Used only by recovery.
use super::super::{ctx::Ctx, node::rpc};
use crate::gateway::errors::GatewayResult;
use alloy_primitives::{Address, U64};
use serde_json::json;

async fn count(ctx: &Ctx, wallet: Address, block: u64) -> GatewayResult<u64> {
    rpc::call::<U64>(
        ctx,
        "eth_getTransactionCount",
        json!([wallet, format!("{block:#x}")]),
    )
    .await
    .map(|n| n.to())
}

pub(in crate::venues::bsc_dex) async fn height(
    ctx: &Ctx,
    wallet: Address,
    nonce: u64,
    mut low: u64,
) -> GatewayResult<Option<u64>> {
    let depth = ctx.int("send.deposit_confirmations")?;
    let head = rpc::call::<U64>(ctx, "eth_blockNumber", json!([]))
        .await?
        .to::<u64>();
    let Some(mut high) = head.checked_sub(depth).filter(|h| *h >= low) else {
        return Ok(None);
    };
    if count(ctx, wallet, high).await? <= nonce {
        return Ok(None);
    }
    // A pruned historical state is an unresolved intent.
    while low < high {
        let mid = low + (high - low) / 2;
        if count(ctx, wallet, mid).await? > nonce {
            high = mid;
        } else {
            low = mid + 1;
        }
    }
    Ok(Some(low))
}
