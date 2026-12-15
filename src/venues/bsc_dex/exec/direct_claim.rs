//! Reserve the exact calldata observed by the existing BSC router simulation.
//! Warm nonces are a hint only; the original latest-node nonce, output balance,
//! byte-for-byte calldata and native value are rechecked before any early POST.
use super::super::{
    ctx::Ctx,
    send::tip_variants::{self, Manifest, TradeProof, preintent},
    wallet::nonce::{Hold, Slot},
};
use super::{plan::Plan, swap_ctx::SwapCtx, txs::Env};
use crate::{
    core::types::TradeRequest,
    gateway::errors::{ErrorCode, GatewayResult},
};
use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
use futures_util::{
    FutureExt,
    future::{BoxFuture, Shared},
};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};

type Reservation = Shared<BoxFuture<'static, GatewayResult<preintent::Intent>>>;
pub(super) type Family = Shared<BoxFuture<'static, GatewayResult<Manifest>>>;
#[derive(Default)]
struct Work {
    reserved: Option<Reservation>,
    adoption: Option<Family>,
    armed: bool,
}
struct Early {
    ctx: Ctx,
    proof: TradeProof,
    wallet: Address,
    nonce: u64,
    queue: String,
    hold: Hold,
    work: Mutex<Work>,
    sent: AtomicBool,
}
tokio::task_local! {static SLOT: Arc<Early>;}
struct Cleanup(Arc<Early>);
impl Drop for Cleanup {
    fn drop(&mut self) {
        let early = self.0.clone();
        if early.sent.load(Ordering::Acquire) {
            return;
        }
        let work = early.work.lock().unwrap();
        let (reserved, adopted) = (work.reserved.clone(), work.adoption.clone());
        drop(work);
        let Some(reserved) = reserved else { return };
        tokio::spawn(async move {
            let Ok(i) = reserved.await else {
                return;
            };
            if let Some(adopted) = adopted
                && let Ok(m) = adopted.await
            {
                if matches!(
                    tip_variants::release_owned_unsent(&early.ctx, &m).await,
                    Ok(true)
                ) {
                    early.hold.queue_ref().release_if(m.root);
                }
            } else if matches!(preintent::release(&early.ctx, &i).await, Ok(true)) {
                early.hold.queue_ref().release_if(i.anchor);
            }
        });
    }
}
pub(in crate::venues::bsc_dex) async fn scope<T>(
    env: &Env,
    slot: &Slot,
    req: &TradeRequest,
    parse: impl FnOnce() -> SwapCtx,
    future: impl std::future::Future<Output = T>,
) -> T {
    let ctx = &env.ctx;
    let hint = slot.next_hint();
    if !ctx.chain_id().is_some_and(super::ur_tip::pinned_chain)
        || hint.is_none()
        || !ctx.settings.matrix_tips_enabled()
        || crate::gateway::settlement_intent::active()
        || req.deal_id.is_empty()
        || req.venue != ctx.venue()
        || crate::gateway::tip_budget::current().is_none()
    {
        return future.await;
    }
    let Ok(wallet) = ctx.wallet() else {
        return future.await;
    };
    let proof = TradeProof {
        request: req.clone(),
        account: ctx.account.clone(),
        native_usdt: crate::gateway::tip_budget::current().and_then(|v| v.native_usdt),
        parse: parse(),
    };
    if proof.parse.wallet != Some(slot.from) {
        return future.await;
    }
    let early = Arc::new(Early {
        ctx: ctx.clone(),
        nonce: hint.unwrap(),
        wallet: slot.from,
        queue: wallet.queue_key,
        hold: slot.hold(),
        proof,
        work: Mutex::default(),
        sent: AtomicBool::new(false),
    });
    let _cleanup = Cleanup(early.clone());
    SLOT.scope(early, future).await
}

pub(in crate::venues::bsc_dex) fn capture(ctx: &Ctx, plan: &Plan, block: u64, data: &Bytes) {
    if !super::ur_tip::pinned_router(plan.router) || !plan.approvals.is_empty() {
        return;
    }
    let _ = SLOT.try_with(|s| {
        let Some(budget) = crate::gateway::tip_budget::current() else {
            return;
        };
        let ready: Vec<_> = super::super::send::channels::of(ctx)
            .filter_map(|ch| super::super::send::ready::prepare(ctx, ch).ok())
            .collect();
        if super::super::send::tip(&ready).is_some()
            || !ready.iter().any(|r| {
                if !r.ch.tips
                    || (r.ch.bundle == Some(super::super::send::channel::Bundle::Bloxroute)
                        && r.method != crate::core::types::SendMethod::Bundle)
                {
                    return false;
                }
                let scope = crate::settings::scope::Scope::Channel(r.ch.id.into());
                let Some((matrix, payee)) = ctx.settings.channel_payment(&scope) else {
                    return false;
                };
                if payee == s.wallet || !super::atomic_tip::destination(ctx, r.ch.id, payee) {
                    return false;
                }
                let Some(gas) = super::atomic_tip::router_capability(ctx, plan.router, data, payee)
                else {
                    return false;
                };
                super::super::send::matrix_plan::quote(
                    &matrix,
                    payee,
                    budget,
                    r.min_gas_wei.max(U256::from(1)),
                    gas,
                )
                .is_some()
            })
        {
            return;
        }
        let mut work = s.work.lock().unwrap();
        if work.reserved.is_some() || plan.wallet != s.wallet {
            return;
        }
        let mut token = [0u8; 32];
        if getrandom::fill(&mut token).is_err() {
            return;
        }
        let i = preintent::Intent {
            chain: super::ur_tip::PINNED_CHAIN,
            venue: ctx.venue().0,
            account: ctx.account.clone(),
            queue: s.queue.clone(),
            wallet: s.wallet,
            nonce: s.nonce,
            start_block: block,
            to: plan.router,
            value: plan.value(),
            input_hash: keccak256(data),
            proof: s.proof.clone(),
            anchor: B256::from(token),
        };
        let s = s.clone();
        // Решение 502: класс срочности родителя (Trade на пути сделки) — в задачу (task_local не наследуется).
        let task = tokio::spawn(crate::gateway::urgency::inherit(async move {
            if let Err(error) = preintent::reserve(&s.ctx, &i).await {
                if error.code == ErrorCode::OutcomeUnknown {
                    // The writer may have committed after losing its acknowledgement.
                    // Keep this generation stopped until ledger reconciliation.
                    s.hold.halt(error.message.clone(), i.nonce, i.anchor);
                }
                return Err(error);
            }
            s.hold.halt(
                "Ожидается исход прямого свопа BSC".into(),
                i.nonce,
                i.anchor,
            );
            Ok(i)
        }));
        let ctx = ctx.clone();
        work.reserved = Some(
            async move {
                task.await
                    .map_err(|e| ctx.err(ErrorCode::OutcomeUnknown, e.to_string()))?
            }
            .boxed()
            .shared(),
        );
    });
}

/// A changed route must release its own early reservation before the established
/// durable-root path can reserve the same nonce. No unrelated owner is released.
pub(super) async fn confirm(
    ctx: &Ctx,
    wallet: Address,
    nonce: u64,
    to: Option<Address>,
    value: U256,
    data: &Bytes,
    ordinary_only: bool,
) -> GatewayResult<Option<preintent::Intent>> {
    let Some(s) = SLOT.try_with(Clone::clone).ok() else {
        return Ok(None);
    };
    let reserved = s.work.lock().unwrap().reserved.clone();
    let Some(reserved) = reserved else {
        return Ok(None);
    };
    let i = match reserved.await {
        Ok(i) => i,
        Err(e) if e.code == ErrorCode::NonceConflict && s.nonce != nonce => {
            s.work.lock().unwrap().reserved = None;
            return Ok(None);
        }
        Err(e) => return Err(e),
    };
    if !ordinary_only
        && i.wallet == wallet
        && i.nonce == nonce
        && Some(i.to) == to
        && i.value == value
        && i.input_hash == keccak256(data)
    {
        return Ok(Some(i));
    }
    if !preintent::release(ctx, &i).await? {
        return Err(ctx.err(
            ErrorCode::OutcomeUnknown,
            "early router reservation changed",
        ));
    }
    s.hold.queue_ref().release_if(i.anchor);
    s.work.lock().unwrap().reserved = None;
    Ok(None)
}

pub(super) fn promote(
    ctx: &Ctx,
    i: preintent::Intent,
    root: B256,
    snapshot: Option<tip_variants::InlineSnapshot>,
) -> Family {
    let s = SLOT.with(Clone::clone);
    let proof = tip_variants::bound_proof();
    let hold = s.hold.clone();
    let ctx = ctx.clone();
    let err_ctx = ctx.clone();
    let nonce = i.nonce;
    // Решение 502: класс срочности родителя (Trade на пути сделки) — в задачу (task_local не наследуется).
    let job = tokio::spawn(crate::gateway::urgency::inherit(async move {
        let m = preintent::adopt(&ctx, &i, root, proof, snapshot).await?;
        hold.halt("Ожидается исход прямого свопа BSC".into(), m.nonce, m.root);
        Ok(m)
    }));
    let family = async move {
        let outcome = job
            .await
            .map_err(|e| err_ctx.err(ErrorCode::OutcomeUnknown, e.to_string()))
            .and_then(|result| result);
        outcome.map_err(|e| {
            e.pending(crate::gateway::pending::PendingRef {
                venue_ref: Some(root.to_string()),
                nonce: Some(nonce),
                ..Default::default()
            })
        })
    }
    .boxed()
    .shared();
    let mut work = s.work.lock().unwrap();
    work.armed = true;
    work.adoption = Some(family.clone());
    family
}
pub(super) fn pending() -> bool {
    SLOT.try_with(|s| s.work.lock().unwrap().reserved.is_some())
        .unwrap_or(false)
}
pub(in crate::venues::bsc_dex) fn before_post() {
    let _ = SLOT.try_with(|s| {
        if s.work.lock().unwrap().armed {
            s.sent.store(true, Ordering::Release);
        }
    });
}
