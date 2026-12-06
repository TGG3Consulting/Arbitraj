//! Signed alternatives for one wallet nonce. Persist only public commitments before a channel POST.
use alloy_primitives::{Address, B256, U64, U256, keccak256};
use serde::{Deserialize, Serialize};

use super::super::exec::swap_ctx::SwapCtx;
use super::super::num;
use super::receipt::Receipt;
use crate::core::types::{ChainTx, TradeRequest};

mod cancellation;
mod outcome;
pub(in crate::venues::bsc_dex) mod preintent;
mod queue;
pub(in crate::venues::bsc_dex) use outcome::record_canonical;
pub use outcome::{CostFact, record, recorded};
mod store;
pub use cancellation::{before_cancel, cancels};
pub(in crate::venues::bsc_dex) use store::require_active;
pub use store::{
    InlineSnapshot, append, append_batch, begin, begin_reserved, begin_reserved_with, load,
    owner_root, proof, release_owned_unsent, release_unsent, root_claim, root_claim_inline,
};

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Variant {
    pub hash: B256,
    pub channel: String,
    pub executor: Address,
    /// True only for a signed BSC router call with a mandatory native TRANSFER command.
    /// Previous manifests require the V6 event, including after an upgrade or restart.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub direct_router: bool,
    pub payee: Address,
    pub value: U256,
    /// Upper bound from the admission of this replacement, including its extra gas.
    /// Historical manifests can contain only the signed native value.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub planned_cost_usdt: Option<rust_decimal::Decimal>,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
pub struct Manifest {
    pub root: B256,
    pub wallet: Address,
    pub nonce: u64,
    pub chain_id: u64,
    #[serde(default)]
    pub generation: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub queue_key: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inline_pending: bool,
    pub variants: Vec<Variant>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct TradeProof {
    pub request: TradeRequest,
    #[serde(default)]
    pub native_usdt: Option<rust_decimal::Decimal>,
    #[serde(default)]
    pub account: Option<String>,
    pub parse: SwapCtx,
}

tokio::task_local! { static TRADE: TradeProof; }

pub(in crate::venues::bsc_dex) fn bound_proof() -> Option<TradeProof> {
    TRADE.try_with(Clone::clone).ok()
}

pub fn trade_bound(ctx: &super::super::ctx::Ctx, wallet: Address) -> bool {
    TRADE
        .try_with(|p| {
            p.parse.wallet == Some(wallet)
                && p.request.venue.0 == ctx.place.id
                && !p.request.deal_id.is_empty()
        })
        .unwrap_or(false)
}

pub async fn with_trade<T>(
    req: &TradeRequest,
    sc: &SwapCtx,
    future: impl std::future::Future<Output = T>,
) -> T {
    if crate::gateway::tip_budget::current().is_some() {
        TRADE
            .scope(
                TradeProof {
                    request: req.clone(),
                    account: None,
                    native_usdt: crate::gateway::tip_budget::current().and_then(|v| v.native_usdt),
                    parse: sc.clone(),
                },
                future,
            )
            .await
    } else {
        future.await
    }
}

impl Variant {
    fn confirm_payment(&self, chain_id: u64, wallet: Address, r: &Receipt) -> Result<(), String> {
        let emitter = if self.direct_router {
            // The signed transaction hash commits to the complete call and exact native value.
            // The pinned router reverts the whole call if its mandatory transfer fails.
            if chain_id != 56
                || !super::super::exec::ur_tip::pinned_router(self.executor)
                || r.from != Some(wallet)
                || r.to != Some(self.executor)
            {
                return Err("direct tip receipt differs from signed BSC router payment".into());
            }
            use crate::venues::bsc_dex::exec::{atomic_tip::BLOXROUTE, ur_tip::FORWARDER};
            if (self.channel == "bloxroute_cloud") != (self.payee == BLOXROUTE) {
                return Err("invalid direct bloXroute channel or final beneficiary".into());
            }
            if self.payee != BLOXROUTE {
                return Ok(());
            }
            FORWARDER
        } else {
            self.executor
        };
        let signature = keccak256(b"ChannelTipPaid(address,uint256)");
        let mut events = r
            .logs
            .iter()
            .filter(|l| l.address() == emitter && l.topics().first() == Some(&signature));
        let log = events
            .next()
            .ok_or("missing ChannelTipPaid from signed payment contract")?;
        if events.next().is_some()
            || log.topics().len() != 2
            || log.topics()[1] != self.payee.into_word()
            || log.data().data.len() != 32
            || U256::from_be_slice(log.data().data.as_ref()) != self.value
        {
            return Err("ChannelTipPaid differs from signed payment".into());
        }
        Ok(())
    }
}

impl Manifest {
    pub fn empty(root: B256, wallet: Address, nonce: u64, chain_id: u64) -> Self {
        Self {
            root,
            wallet,
            nonce,
            chain_id,
            generation: 0,
            queue_key: None,
            inline_pending: false,
            variants: Vec::new(),
        }
    }

    pub fn remember(&mut self, v: Variant) {
        if !self.variants.contains(&v) {
            self.variants.push(v);
        }
    }

    pub fn hashes(&self) -> Vec<B256> {
        let mut hashes = vec![self.root];
        for v in &self.variants {
            if !hashes.contains(&v.hash) {
                hashes.push(v.hash);
            }
        }
        hashes
    }

    pub fn channels(&self, hash: B256) -> Vec<String> {
        self.variants
            .iter()
            .filter(|v| v.hash == hash)
            .map(|v| v.channel.clone())
            .collect()
    }

    /// Value and gas both come from the receipt of the signed winner. Its gas includes the internal transfer.
    fn payment(&self, r: &Receipt) -> Result<(B256, Option<rust_decimal::Decimal>), String> {
        let hash = r
            .transaction_hash
            .ok_or("receipt missing transactionHash")?;
        if r.status > U64::from(1u8) {
            return Err("invalid receipt status".into());
        }
        let mut paid = None;
        if hash != self.root {
            let v = self
                .variants
                .iter()
                .find(|v| v.hash == hash)
                .ok_or("unregistered swap hash")?;
            if r.status == U64::from(1u8) {
                v.confirm_payment(self.chain_id, self.wallet, r)?;
                paid = Some(
                    num::to_decimal(v.value, num::BNB_DECIMALS)
                        .ok_or("tip exceeds Decimal precision")?,
                );
            }
        }
        Ok((hash, paid))
    }

    pub fn apply(&self, r: &Receipt, chain: &mut ChainTx) -> Result<(), String> {
        let (hash, paid) = self.payment(r)?;
        chain.hash = hash;
        chain.tip_bnb = paid;
        chain.tip_gas_bnb = None;
        chain.tip_hash = None;
        Ok(())
    }
}

#[cfg(test)]
#[path = "tip_variants/ur_payment_tests.rs"]
mod ur_payment_tests;
