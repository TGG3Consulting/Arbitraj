//! Подготовка и параллельная подпись атомарных выплат каналам одного свопа.
//! Вызывается из exec/txs.rs после допуска. Использует проверенный V6, снимок
//! матрицы и курса, имеющийся баланс, подписант кошелька и журнал tip_variants.
use futures_util::FutureExt;
use std::collections::BTreeMap;

use alloy::signers::local::PrivateKeySigner;
use alloy::sol;
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, TxKind, U256};

use super::super::{
    ctx::Ctx,
    send::{
        self,
        matrix_plan::Payment,
        ready::Ready,
        sequencer_cond::Terms,
        stats::Stats,
        tip_variants::{self, Manifest, Variant},
        tx_price::TxPrice,
    },
};
use crate::gateway::errors::GatewayResult;

sol! {
    function executeWithTip(bytes swapCall, address recipient, uint256 tipWei) external payable returns (uint256 received);
}

/// All payments spend the same sender nonce; only the largest extra debit has to fit.
pub(super) struct Plan {
    executor: Address,
    /// Решение 566 (Wrap::Flash): цель — заёмщик FlashCycle; Some(исполнитель заёмщика — он испускает ChannelTipPaid):
    /// вариант — тот же flash с tipTo / tipWei (exec/flash/tip.rs), а не executeWithTip исполнителя.
    pub(super) flash: Option<Address>,
    router_floor: Option<U256>,
    signed: BTreeMap<&'static str, tokio::sync::watch::Receiver<Option<(Bytes, Variant)>>>,
    payments: BTreeMap<&'static str, Payment>,
    pub extra_wei: U256,
    expires: std::time::Instant,
    policies: BTreeMap<&'static str, std::sync::Arc<crate::settings::tip_matrix::Matrix>>,
    #[cfg(test)]
    slow: Option<&'static str>,
}

impl Plan {
    /// Freezes each eligible channel payment within the wallet and admission budgets.
    /// Returns None when every selected channel should send the bare swap.
    pub fn prepare(
        ctx: &Ctx,
        ready: &[Ready],
        to: TxKind,
        data: &Bytes,
        cap: U256,
        wallet: Address,
    ) -> Option<Self> {
        let budget = crate::gateway::tip_budget::current()?;
        if !tip_variants::trade_bound(ctx, wallet) {
            return None;
        }
        let TxKind::Call(executor) = to else {
            return None;
        };
        let router_floor = if super::ur_tip::pinned_router(executor) {
            Some(super::swap_send::tipped_router_floor()?)
        } else {
            None
        };
        let mut payments = BTreeMap::new();
        let mut policies = BTreeMap::new();
        for channel in ready {
            if !channel.ch.tips
                || (channel.ch.bundle == Some(send::channel::Bundle::Bloxroute)
                    && channel.method != crate::core::types::SendMethod::Bundle)
            {
                continue;
            }
            let scope = crate::settings::scope::Scope::Channel(channel.ch.id.into());
            let Some((policy, recipient)) = ctx.settings.channel_payment(&scope) else {
                continue;
            };
            if !super::atomic_tip::destination(ctx, channel.ch.id, recipient) {
                continue;
            }
            let extra = if super::ur_tip::pinned_router(executor) {
                if recipient == wallet { continue; }
                super::atomic_tip::router_capability(ctx, executor, data, recipient)
            } else {
                super::atomic_tip::capability(ctx, to, data, recipient)
            };
            let Some(extra) = extra else {
                continue;
            };
            let Some(payment) = send::matrix_plan::quote(&policy, recipient, budget, cap, extra)
            else {
                continue;
            };
            policies.insert(channel.ch.id, policy);
            payments.insert(channel.ch.id, payment);
        }
        let flash = super::flash::tip::is_flash(data).then(|| ctx.borrower().map(|(_, x, _)| x)).flatten();
        (!payments.is_empty()).then_some(Self {
            executor,
            flash,
            router_floor,
            signed: BTreeMap::new(),
            payments,
            policies,
            extra_wei: U256::ZERO,
            expires: budget.expires,
            #[cfg(test)]
            slow: None,
        })
    }

    /// Starts independent signatures during the existing balance request. No encoded transaction leaves this process.
    #[allow(clippy::too_many_arguments)]
    pub fn sign_early(
        &mut self,
        ctx: &Ctx,
        key: &PrivateKeySigner,
        chain: u64,
        nonce: u64,
        gas: u64,
        value: U256,
        data: &Bytes,
        price: TxPrice,
    ) {
        for (&channel, &p) in &self.payments {
            if std::time::Instant::now() >= self.expires {
                break;
            }
            let (Some(total), Some(limit)) = (
                value.checked_add(p.amount_wei),
                gas.checked_add(p.extra_gas),
            ) else {
                continue;
            };
            let executor = self.executor;
            let flash = self.flash;
            let router_floor = self.router_floor;
            let input = data.clone();
            let signer = key.clone();
            let wallet_for_check = key.address();
            let ctx = ctx.clone();
            let (tx, rx) = tokio::sync::watch::channel(None);
            self.signed.insert(channel, rx);
            let expires = self.expires;
            #[cfg(test)]
            let slow = self.slow == Some(channel);
            tokio::task::spawn_blocking(move || {
                #[cfg(test)]
                if slow {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                if std::time::Instant::now() >= expires || tx.is_closed() {
                    return;
                }
                let direct_router = router_floor.is_some();
                let wrapped = if let Some(floor) = router_floor {
                    let recipient = if p.recipient == super::atomic_tip::BLOXROUTE {
                        super::ur_tip::FORWARDER
                    } else { p.recipient };
                    let Some(input) = super::ur_tip::with_payment(&input, wallet_for_check, value, floor, recipient, p.amount_wei) else {
                        return;
                    };
                    input
                } else if flash.is_some() {
                    // Решение 566 (Wrap::Flash): чаевые — внутри займа (tipTo / tipWei вызова flash).
                    let Some(input) = super::flash::tip::with_tip(&input, p.recipient, p.amount_wei) else {
                        return;
                    };
                    input.to_vec()
                } else {
                    executeWithTipCall {
                        swapCall: input,
                        recipient: p.recipient,
                        tipWei: p.amount_wei,
                    }.abi_encode()
                };
                if let Ok(sig) = price.sign(
                    &ctx,
                    &signer,
                    "Подпись свопа с чаевыми",
                    chain,
                    nonce,
                    limit,
                    (TxKind::Call(executor), total, wrapped.into()),
                ) {
                    let v = Variant {
                        hash: sig.hash,
                        channel: channel.into(),
                        direct_router,
                        executor: flash.unwrap_or(executor),
                        payee: p.recipient,
                        value: p.amount_wei,
                        planned_cost_usdt: Some(p.max_cost_usdt),
                    };
                    tx.send_replace(Some((sig.raw, v)));
                }
            });
        }
    }

    /// A native sale already reserves BNB for the untipped swap. For the paid
    /// alternative apply the same reserve to the post-tip balance; never double
    /// count a reserve already included in the standard transaction requirement.
    pub fn funded_floor(&self, ctx: &Ctx, value: U256, base_need: U256, checked_need: U256) -> Option<U256> {
        if self.router_floor.is_none() || value.is_zero() {
            return Some(checked_need);
        }
        let reserve = ctx.dec("risk.min_bnb_balance").ok()?;
        let reserve_wei = super::super::num::to_units(reserve, super::super::num::BNB_DECIMALS)?;
        Some(checked_need.max(base_need.checked_add(reserve_wei)?))
    }

    /// Drop unaffordable alternatives before the nonce claim or any network submission.
    pub fn funded(mut self, cap: U256, spare: U256) -> Option<Self> {
        self.extra_wei = U256::ZERO;
        self.payments.retain(|id, p| {
            if !self.signed.contains_key(id) {
                return false;
            }
            let Some(cost) = cap
                .checked_mul(U256::from(p.extra_gas))
                .and_then(|g| g.checked_add(p.amount_wei))
            else {
                return false;
            };
            if cost > spare {
                return false;
            }
            self.extra_wei = self.extra_wei.max(cost);
            true
        });
        (!self.payments.is_empty()).then_some(self)
    }

    /// Snapshot signer mailboxes without waiting or retaining a private key in storage.
    pub(super) fn inline_snapshot(&self) -> tip_variants::InlineSnapshot {
        let mailboxes: Vec<_> = self
            .payments
            .keys()
            .filter_map(|key| self.signed.get(key).cloned())
            .collect();
        let expires = self.expires;
        Box::new(move || {
            if std::time::Instant::now() >= expires {
                return Vec::new();
            }
            mailboxes
                .iter()
                .filter_map(|rx| rx.borrow().as_ref().map(|(_, record)| record.clone()))
                .collect()
        })
    }

    pub fn finished(&self) -> Vec<Variant> {
        if std::time::Instant::now() >= self.expires {
            return Vec::new();
        }
        self.payments
            .keys()
            .filter_map(|id| {
                self.signed
                    .get(id)?
                    .borrow()
                    .as_ref()
                    .map(|(_, v)| v.clone())
            })
            .collect()
    }

    /// Sends one nonce across ready channels and returns the manifest needed to recover a winner.
    /// Definite wire rejections release the nonce claim; uncertain results stay on the tracker.
    #[allow(clippy::too_many_arguments)]
    pub async fn dispatch(
        &self,
        ctx: &Ctx,
        stats: &Stats,
        ready: &[Ready],
        base: &Bytes,
        max_block: u64,
        terms: Terms<'_>,
        manifest: Manifest,
    ) -> GatewayResult<(send::Dispatched, Option<Manifest>)> {
        let family=futures_util::future::ready(Ok(manifest)).boxed().shared();
        self.dispatch_family(ctx,stats,ready,base,max_block,terms,family).await
    }

    #[allow(clippy::too_many_arguments)]
    pub(super) async fn dispatch_family(
        &self, ctx:&Ctx, stats:&Stats, ready:&[Ready], base:&Bytes,
        max_block:u64, terms:Terms<'_>, family:super::direct_claim::Family,
    ) -> GatewayResult<(send::Dispatched, Option<Manifest>)> {
        let attempt = {
            let signed = self.finished();
            let batch = &signed;
            // Only paying channels poll the shared SQLite write. Every bare channel can POST
            // immediately after the root is durable, including while the alias writer is blocked.
            let confirmed=family.clone();
            let commit = async move {
                let Ok(pending)=confirmed.await else{return false};
                let additional:Vec<_>=batch.iter().filter(|v| !pending.variants.contains(v)).cloned().collect();
                additional.is_empty() || tip_variants::append_batch(ctx, &pending, &additional).await.is_ok()
            }
            .shared();
            send::dispatch_variants(ctx, stats, ready, base, max_block, terms, |r| {
                let channel = r.ch.id;
                let commit = commit.clone();
                let confirmed=family.clone();
                let payment = self.payments.get(channel).copied();
                async move {
                    let payload = async {
                        let p = payment?;
                        let authorized = || {
                            let scope = crate::settings::scope::Scope::Channel(channel.into());
                            let (active, recipient) = ctx.settings.channel_payment(&scope)?;
                            (std::sync::Arc::ptr_eq(self.policies.get(channel)?, &active)
                                && recipient == p.recipient)
                                .then_some(())
                        };
                        authorized()?;
                        if std::time::Instant::now() >= self.expires {
                            return None;
                        }
                        let mut rx = self.signed.get(channel)?.clone();
                        let (raw, record) = tokio::time::timeout_at(
                            self.expires.into(),
                            rx.wait_for(Option::is_some),
                        )
                        .await
                        .ok()?
                        .ok()?
                        .as_ref()?
                        .clone();
                        let pending=confirmed.clone().await.ok()?;
                        if !pending.variants.contains(&record) {
                            let registered = async {
                                if batch.contains(&record) {
                                    commit.await
                                } else {
                                    tip_variants::append(ctx, &pending, &record).await.is_ok()
                                }
                            };
                            if !tokio::time::timeout_at(self.expires.into(), registered)
                                .await
                                .ok()?
                            {
                                return None;
                            }
                        }
                        if std::time::Instant::now() >= self.expires {
                            return None;
                        }
                        authorized()?;
                        Some((raw, record))
                    }
                    .await;
                    if payment.is_some() && payload.is_none() {
                        tip_variants::require_active(ctx, &confirmed.await?).await?;
                    }
                    Ok(payload)
                }
            })
            .await
        };
        let mut manifest=family.await?;
        let (dispatched, records) = match attempt {
            Ok(result) => result,
            Err(e) if e.code == crate::gateway::errors::ErrorCode::ChannelRejected => {
                tip_variants::release_unsent(ctx, &manifest).await?;
                return Err(e);
            }
            Err(e) => return Err(e),
        };
        // Recovery knows every precommitted candidate. The running watcher needs only submitted hashes.
        manifest.variants.clear();
        for record in records {
            manifest.remember(record);
        }
        Ok((dispatched, Some(manifest)))
    }
}

#[cfg(test)]
#[path = "variant_send_tests.rs"]
mod tests;
