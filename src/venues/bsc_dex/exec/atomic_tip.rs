//! Atomic tip eligibility. RPC is isolated to the market subscription worker.
//! The send path only looks up evidence and prices the bounded wrapper.
use std::collections::{BTreeSet, HashMap};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, TxKind};
use serde_json::json;

use super::executor::{abi::ArbExecutor, code::Version, onchain};
use super::super::{ctx::Ctx, node::rpc, send::channels};
use crate::settings::scope::Scope;

type AttestedRecipients = HashMap<(&'static str, u64, Address), Instant>;
static EOAS: LazyLock<Mutex<AttestedRecipients>> = LazyLock::new(Mutex::default);
const TTL: Duration = Duration::from_secs(60);

/// Verify the exact destination in advance and refresh only configured matrix channels.
pub async fn warm(ctx: Ctx) {
    let mut tick = tokio::time::interval(Duration::from_secs(20));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    loop {
        tick.tick().await;
        let Ok(chain) = super::super::node::chain_id::chain_id(&ctx) else { continue };
        let mut recipients = BTreeSet::new();
        for channel in channels::of(&ctx).filter(|c| c.tips) {
            let scope = Scope::Channel(channel.id.into());
            if ctx.settings.flag_in("channel.tip_matrix_enabled", &scope).unwrap_or(false)
                && ctx.settings.flag_in("channel.enabled", &scope).unwrap_or(false)
                && ctx.settings.get_exact("channel.tip_matrix", &scope).is_some()
                && let Ok(address) = ctx.settings.address_in("channel.tip_address", &scope)
                && valid_address(address)
            {
                recipients.insert(address);
            }
        }
        if !recipients.is_empty() {
            for wallet in ctx.settings.accounts().wallets() {
                onchain::warm(&ctx.with_account(&wallet.id)).await;
            }
        }
        let mut checked = Vec::new();
        for address in recipients {
            let code = rpc::call::<Bytes>(&ctx, "eth_getCode", json!([address, "latest"])).await;
            if code.is_ok_and(|bytes| bytes.is_empty()) {
                checked.push((address, Instant::now()));
            }
        }
        let mut seen = EOAS.lock().unwrap_or_else(|p| p.into_inner());
        seen.retain(|(venue, id, _), at| (*venue != ctx.place.id || *id != chain) && at.elapsed() <= TTL);
        seen.extend(checked.into_iter().map(|(a,t)| ((ctx.place.id,chain,a),t)));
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
/// The extra allocation price is only a maximum debit, never receipt accounting.
pub(super) fn capability(ctx: &Ctx, to: TxKind, calldata: &Bytes, recipient: Address) -> Option<u64> {
    let TxKind::Call(executor) = to else { return None };
    let selector = calldata.get(..4)?;
    if calldata.len() > 16 * 1024 || !valid_address(recipient) ||
        (selector != ArbExecutor::executeCall::SELECTOR && selector != ArbExecutor::executeNativeCall::SELECTOR) ||
        ctx.exec_info()? != (executor, Some(Version::V6)) ||
        !onchain::atomic_owner(ctx, executor).is_some_and(|owner| owner != recipient)
    {
        return None;
    }
    let seen = EOAS.lock().unwrap_or_else(|p| p.into_inner());
    seen.get(&(ctx.place.id, super::super::node::chain_id::chain_id(ctx).ok()?, recipient)).filter(|at| at.elapsed() <= TTL).map(|_| 90_000)
}
