//! Recover a bare BSC swap included after its durable intent but before its signed root was registered.
use super::super::{
    ctx::Ctx,
    node::rpc,
    send::{
        canonical_receipt, mined_nonce, receipt,
        tip_variants::{Manifest, preintent},
    },
};
use super::queue_ref::QueueRef;
use crate::gateway::errors::GatewayResult;
use alloy_primitives::{Address, B256, Bytes, U64, U256, keccak256};
use serde::Deserialize;
use serde_json::json;

#[derive(Deserialize)]
struct Transaction {
    hash: B256,
    from: Address,
    nonce: U64,
    to: Option<Address>,
    value: U256,
    input: Bytes,
}

#[derive(Deserialize)]
struct Block {
    number: U64,
    hash: B256,
    transactions: Vec<Transaction>,
}

impl Transaction {
    fn matches(&self, wallet: Address, nonce: u64, to: Address, value: U256, input: B256) -> bool {
        self.from == wallet
            && self.nonce.to::<u64>() == nonce
            && self.to == Some(to)
            && self.value == value
            && keccak256(&self.input) == input
    }
}

fn included_at(
    r: &receipt::Receipt,
    tx: &Transaction,
    block: B256,
    height: U64,
    index: usize,
) -> bool {
    r.transaction_hash == Some(tx.hash)
        && r.from == Some(tx.from)
        && r.to == tx.to
        && r.block_hash == Some(block)
        && r.block_number == height
        && r.transaction_index == U64::try_from(index).ok()
}
pub(super) enum Recovery {
    Ordinary,
    Waiting,
    Foreign(B256),
    Adopted(Manifest),
}

pub(super) async fn recover(
    ctx: &Ctx,
    queue: &QueueRef,
    wallet: Address,
    nonce: u64,
    anchor: B256,
) -> GatewayResult<Recovery> {
    if ctx.chain_id() != Some(56) {
        return Ok(Recovery::Ordinary);
    }
    let Some(intent) = preintent::load(ctx, wallet, nonce).await? else {
        return Ok(Recovery::Ordinary);
    };
    if intent.anchor != anchor {
        return Ok(Recovery::Ordinary);
    }
    if intent.wallet != wallet
        || intent.nonce != nonce
        || ctx.chain_id() != Some(intent.chain)
        || ctx.venue().0 != intent.venue
        || ctx.account != intent.account
        || ctx.wallet()?.queue_key != intent.queue
        || !super::super::exec::ur_tip::pinned_router(intent.to)
    {
        return Ok(Recovery::Waiting);
    }
    let Some(height) = mined_nonce::height(ctx, wallet, nonce, intent.start_block).await? else {
        return Ok(Recovery::Waiting);
    };
    let block = rpc::call::<Option<Block>>(
        ctx,
        "eth_getBlockByNumber",
        json!([format!("{height:#x}"), true]),
    )
    .await?;
    let Some(block) = block.filter(|b| b.number.to::<u64>() == height) else {
        return Ok(Recovery::Waiting);
    };
    let Some((index, tx)) = block
        .transactions
        .iter()
        .enumerate()
        .find(|(_, tx)| tx.from == wallet && tx.nonce == U64::from(nonce))
    else {
        return Ok(Recovery::Waiting);
    };
    let Some(included) = receipt::read(ctx, tx.hash).await? else {
        return Ok(Recovery::Waiting);
    };
    if !included_at(&included, tx, block.hash, block.number, index) {
        return Ok(Recovery::Waiting);
    }
    canonical_receipt::verify(ctx, tx.hash, &included).await?;
    if !tx.matches(wallet, nonce, intent.to, intent.value, intent.input_hash) {
        return Ok(Recovery::Foreign(tx.hash));
    }
    let _guard = queue.locked().await;
    if !matches!(queue.state(), crate::core::types::WalletQueueState::Halted { nonce: Some(n), hash: Some(h), .. } if n == nonce && h == anchor)
    {
        return Ok(Recovery::Waiting);
    }
    let manifest = preintent::adopt_bare(ctx, &intent, tx.hash).await?;
    if !queue.replace_anchor(anchor, manifest.root, nonce) {
        return Ok(Recovery::Waiting);
    }
    Ok(Recovery::Adopted(manifest))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn archived_bare_swaps_bind_nonce_wallet_target_value_and_full_input() {
        for raw in [
            include_str!("../../../../tests/data/bsc_ur_tip/beldex-call.json"),
            include_str!("../../../../tests/data/bsc_ur_tip/mnsry-sell-call.json"),
        ] {
            let mut tx: Transaction = serde_json::from_str(raw).unwrap();
            let (sender, nonce, router, value, input) = (
                tx.from,
                tx.nonce.to::<u64>(),
                tx.to.unwrap(),
                tx.value,
                keccak256(&tx.input),
            );
            assert!(tx.matches(sender, nonce, router, value, input));
            assert!(!tx.matches(Address::ZERO, nonce, router, value, input));
            assert!(!tx.matches(sender, nonce + 1, router, value, input));
            assert!(!tx.matches(sender, nonce, router, value + U256::ONE, input));
            assert!(!tx.matches(sender, nonce, Address::ZERO, value, input));
            tx.input = Bytes::copy_from_slice(&tx.input[..tx.input.len() - 1]);
            assert!(!tx.matches(sender, nonce, router, value, input));
        }
    }
    #[test]
    fn a_replaced_block_or_wrong_position_cannot_adopt_the_bare_hash() {
        let tx: Transaction = serde_json::from_str(include_str!(
            "../../../../tests/data/bsc_ur_tip/beldex-call.json"
        ))
        .unwrap();
        let mut r: receipt::Receipt = serde_json::from_str(include_str!(
            "../../../../tests/data/bsc_ur_tip/beldex-receipt.json"
        ))
        .unwrap();
        let height = r.block_number;
        let position = usize::try_from(r.transaction_index.unwrap().to::<u64>()).unwrap();
        let block = r.block_hash.unwrap();
        assert!(included_at(&r, &tx, block, height, position));
        assert!(!included_at(&r, &tx, B256::ZERO, height, position));
        assert!(!included_at(&r, &tx, block, height, position + 1));
        r.transaction_hash = Some(B256::ZERO);
        assert!(!included_at(&r, &tx, block, height, position));
    }
}

#[cfg(test)]
#[path = "preintent_recover_tests.rs"]
mod replay;
