//! Atomic tip eligibility. RPC is isolated to the market subscription worker.
//! The send path only looks up evidence and prices the bounded wrapper.
use std::collections::{BTreeSet, HashMap};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes, TxKind, U64, address, b256, keccak256};
use serde_json::json;

use super::super::{ctx::Ctx, node::rpc, send::channels};
use super::executor::{abi::ArbExecutor, code::Version, onchain};
use crate::settings::scope::Scope;

type AttestedRecipients = HashMap<(&'static str, u64, Address), Instant>;
static RECIPIENTS: LazyLock<Mutex<AttestedRecipients>> = LazyLock::new(Mutex::default);
pub(crate) const BLOXROUTE: Address = address!("6374ca2da5646c73eb444ab99780495d61035f9b");
const PROXY_HASH: B256 = b256!("864cc9ad53b338b82da1f7cab85ab0b3d5c8861acb422b6fec63cf36234f36a6");
const IMPL_SLOT: B256 = b256!("360894a13ba1a3210667c828492db98dca3e2076cc3735a920a3ca505d382bbc");
const IMPL: Address = address!("a3b676e8a8cfb13c606b3e781524e20f99e43575");
const IMPL_HASH: B256 = b256!("e3a7ddd1eab08fd2547a44bc609b454f125f546a0ef35c3de50aac26a4211fc2");
/// Only matrix payments use the provider's currently documented mechanism.
/// Решение 497 (spec-K К-2): зашитый адрес NodeReal удалён — адрес чаевых только из channel.tip_address, канал платит и
/// адрес не совпадает с другим платящим (send/tip_guard.rs); bloXroute — свой документированный адрес.
pub(super) fn destination(ctx: &Ctx, channel: &str, recipient: Address) -> bool {
    match channel {
        "bloxroute_cloud" => recipient == BLOXROUTE,
        _ => {
            recipient != BLOXROUTE
                && super::super::send::tip_guard::state(ctx, channel)
                    == super::super::send::tip_guard::TipState::Pays
                && ctx
                    .settings
                    .address_in("channel.tip_address", &Scope::Channel(channel.into()))
                    .ok()
                    == Some(recipient)
        }
    }
}

fn freshness(ctx: &Ctx) -> Option<Duration> {
    ctx.int("dex.quoter_check_s")
        .ok()
        .filter(|s| *s > 0)
        .map(Duration::from_secs)
}
async fn recipient_at(ctx: &Ctx, chain: u64, address: Address, block: U64) -> bool {
    let Ok(bytes) = rpc::call::<Bytes>(ctx, "eth_getCode", json!([address, block])).await else {
        return false;
    };
    if address != BLOXROUTE {
        return bytes.is_empty();
    }
    if chain != 56 || keccak256(&bytes) != PROXY_HASH {
        return false;
    }
    let Ok(word) =
        rpc::call::<B256>(ctx, "eth_getStorageAt", json!([address, IMPL_SLOT, block])).await
    else {
        return false;
    };
    if word != IMPL.into_word() {
        return false;
    }
    rpc::call::<Bytes>(ctx, "eth_getCode", json!([IMPL, block]))
        .await
        .is_ok_and(|code| keccak256(&code) == IMPL_HASH)
}

/// Verify the exact destination in advance and refresh only configured matrix channels.
pub async fn warm(ctx: Ctx) {
    let mut changes = ctx.settings.subscribe();
    loop {
        let (Some(ttl), Ok(chain)) = (
            freshness(&ctx),
            super::super::node::chain_id::chain_id(&ctx),
        ) else {
            if matches!(
                changes.recv().await,
                Err(tokio::sync::broadcast::error::RecvError::Closed)
            ) {
                return;
            }
            continue;
        };
        let mut recipients = BTreeSet::new();
        for channel in channels::of(&ctx).filter(|c| c.tips) {
            let scope = Scope::Channel(channel.id.into());
            if ctx
                .settings
                .flag_in("channel.tip_matrix_enabled", &scope)
                .unwrap_or(false)
                && ctx
                    .settings
                    .flag_in("channel.enabled", &scope)
                    .unwrap_or(false)
                && ctx
                    .settings
                    .get_exact("channel.tip_matrix", &scope)
                    .is_some()
                && let Ok(address) = ctx.settings.address_in("channel.tip_address", &scope)
                && valid_address(address)
                && destination(&ctx, channel.id, address)
            {
                recipients.insert(address);
            }
        }
        if !recipients.is_empty() {
            for wallet in ctx.settings.accounts().wallets() {
                onchain::warm(&ctx.with_account(&wallet.id)).await;
            }
        }
        let mut verified_routers = Vec::new();
        let mut checked = Vec::new();
        if !recipients.is_empty()
            && let Ok(block) = rpc::call::<U64>(&ctx, "eth_blockNumber", json!([])).await
        {
            if chain == 56 {
                if recipients.contains(&BLOXROUTE)
                    && rpc::call::<Bytes>(
                        &ctx,
                        "eth_getCode",
                        json!([super::ur_tip::FORWARDER, block]),
                    )
                    .await
                    .is_ok_and(|code| keccak256(&code) == super::ur_tip::FORWARDER_RUNTIME)
                {
                    verified_routers.push((super::ur_tip::FORWARDER, Instant::now()));
                }
                for (router, hash) in super::ur_tip::ROUTERS {
                    if rpc::call::<Bytes>(&ctx, "eth_getCode", json!([router, block]))
                        .await
                        .is_ok_and(|code| keccak256(&code) == hash)
                    {
                        verified_routers.push((router, Instant::now()));
                    }
                }
            }
            for address in recipients {
                if recipient_at(&ctx, chain, address, block).await {
                    checked.push((address, Instant::now()));
                }
            }
        }
        {
            let mut routers = VERIFIED_ROUTERS.lock().unwrap_or_else(|p| p.into_inner());
            routers.retain(|(venue, id, _), _| *venue != ctx.place.id || *id != chain);
            routers.extend(
                verified_routers
                    .into_iter()
                    .map(|(a, t)| ((ctx.place.id, chain, a), t)),
            );
        }
        {
            let mut seen = RECIPIENTS.lock().unwrap_or_else(|p| p.into_inner());
            seen.retain(|(venue, id, _), _| *venue != ctx.place.id || *id != chain);
            seen.extend(
                checked
                    .into_iter()
                    .map(|(a, t)| ((ctx.place.id, chain, a), t)),
            );
        }
        // Share the venue's configured contract verification period; refresh before expiry.
        tokio::time::sleep(ttl / 2).await;
    }
}

fn valid_address(a: Address) -> bool {
    a.as_slice()[..18].iter().any(|v| *v != 0)
}

/// Current approved V6, verified recipient, supported selector and bounded input.
/// The two outer calls delegate the same swap data. At <=16 KiB the V6 extra gas is bounded
/// by value CALL to a new account (25k + 9k), cold lookup (2.6k), stipend (2.3k),
/// one LOG2, at most 160 additional calldata bytes (<=6.4k even at 40 gas/byte),
/// and bounded ABI copying and entry checks. 90k includes the EIP-150 forwarding margin.
/// For the pinned dynamic fee proxy, the additional CALL is explicitly capped at 100k.
/// The extra allocation price is only a maximum debit, never receipt accounting.
pub(super) fn capability(
    ctx: &Ctx,
    to: TxKind,
    calldata: &Bytes,
    recipient: Address,
) -> Option<u64> {
    let TxKind::Call(executor) = to else {
        return None;
    };
    let selector = calldata.get(..4)?;
    if calldata.len() > 16 * 1024
        || !valid_address(recipient)
        || (selector != ArbExecutor::executeCall::SELECTOR
            && selector != ArbExecutor::executeNativeCall::SELECTOR)
        || ctx.exec_info()? != (executor, Some(Version::V6))
        || !onchain::atomic_owner(ctx, executor).is_some_and(|owner| owner != recipient)
    {
        return None;
    }
    let ttl = freshness(ctx)?;
    let seen = RECIPIENTS.lock().unwrap_or_else(|p| p.into_inner());
    seen.get(&(
        ctx.place.id,
        super::super::node::chain_id::chain_id(ctx).ok()?,
        recipient,
    ))
    .filter(|at| at.elapsed() <= ttl)
    .map(|_| {
        if recipient == BLOXROUTE {
            190_000
        } else {
            90_000
        }
    })
}

static VERIFIED_ROUTERS: LazyLock<Mutex<AttestedRecipients>> = LazyLock::new(Mutex::default);

/// Both the router and the channel payee were attested by the subscription worker.
/// For bloXroute, the forwarder pins and caps the external call at 100,000 gas
/// plus the EVM value stipend. 210,000 covers this, two CALLs, log and encoding.
pub(super) fn router_capability(
    ctx: &Ctx,
    router: Address,
    input: &Bytes,
    payee: Address,
) -> Option<u64> {
    let chain = super::super::node::chain_id::chain_id(ctx).ok()?;
    if chain != 56 || !super::ur_tip::candidate(input) || !valid_address(payee) {
        return None;
    }
    let ttl = freshness(ctx)?;
    let fresh = |cache: &Mutex<AttestedRecipients>, address| {
        cache
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&(ctx.place.id, chain, address))
            .is_some_and(|seen| seen.elapsed() <= ttl)
    };
    if !fresh(&VERIFIED_ROUTERS, router) || !fresh(&RECIPIENTS, payee) {
        return None;
    }
    if payee == BLOXROUTE {
        return fresh(&VERIFIED_ROUTERS, super::ur_tip::FORWARDER).then_some(210_000);
    }
    Some(90_000)
}
#[cfg(test)]
mod forwarder_tests {
    use super::*;
    use crate::venues::bsc_dex::settings_epoch::tests::ctx;

    #[tokio::test]
    async fn prepared_router_payment_requires_both_fresh_contracts() {
        let ctx = ctx("direct-bloxroute-fee").await;
        let venue = Scope::Venue("bsc_dex".into());
        for (key, value) in [
            ("dex.chain", json!("bsc")),
            ("dex.evm_chain_id", json!(56)),
            ("dex.quoter_check_s", json!(30)),
        ] {
            ctx.settings
                .set(key, venue.clone(), Some(value), "test")
                .await
                .unwrap();
        }
        let d: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/data/bsc_ur_tip/beldex-call.json"
        ))
        .unwrap();
        let router: Address = d["to"].as_str().unwrap().parse().unwrap();
        let input: Bytes = d["input"].as_str().unwrap().parse().unwrap();
        let club = address!("4848489f0b2bedd788c696e2d79b6b69d7484848");
        let key = |a| (ctx.place.id, 56, a);
        let now = Instant::now();
        VERIFIED_ROUTERS.lock().unwrap().insert(key(router), now);
        VERIFIED_ROUTERS
            .lock()
            .unwrap()
            .remove(&key(super::super::ur_tip::FORWARDER));
        RECIPIENTS
            .lock()
            .unwrap()
            .extend([(key(BLOXROUTE), now), (key(club), now)]);
        let fee = |payee| router_capability(&ctx, router, &input, payee);
        assert_eq!(fee(club), Some(90_000));
        assert_eq!(fee(BLOXROUTE), None);
        VERIFIED_ROUTERS
            .lock()
            .unwrap()
            .insert(key(super::super::ur_tip::FORWARDER), now);
        assert_eq!(fee(BLOXROUTE), Some(210_000));
        RECIPIENTS.lock().unwrap().remove(&key(BLOXROUTE));
        assert_eq!(fee(BLOXROUTE), None);
        assert_eq!(fee(club), Some(90_000));
        VERIFIED_ROUTERS
            .lock()
            .unwrap()
            .remove(&key(super::super::ur_tip::FORWARDER));
    }
}
