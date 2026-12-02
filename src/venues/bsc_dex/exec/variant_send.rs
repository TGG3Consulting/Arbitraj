//! Подготовка и параллельная подпись атомарных выплат каналам одного свопа.
//! Вызывается из exec/txs.rs после допуска. Использует проверенный V6, снимок
//! матрицы и курса, имеющийся баланс, подписант кошелька и журнал tip_variants.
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
        gas: u64,
        cap: U256,
        (wallet, spare): (Address, U256),
    ) -> Option<Self> {
        let budget = crate::gateway::tip_budget::current()?;
        if !tip_variants::trade_bound(ctx, wallet) {
            return None;
        }
        let TxKind::Call(executor) = to else {
            return None;
        };
        let mut payments = BTreeMap::new();
        let mut policies = BTreeMap::new();
        let mut extra_wei = U256::ZERO;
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
            if !super::atomic_tip::destination(channel.ch.id, recipient) {
                continue;
            }
            let Some(extra) = super::atomic_tip::capability(ctx, to, data, recipient) else {
                continue;
            };
            if gas.checked_add(extra).is_none() {
                continue;
            }
            let Some(payment) = send::matrix_plan::quote(&policy, recipient, budget, cap, extra)
            else {
                continue;
            };
            let Some(cost) = cap
                .checked_mul(U256::from(payment.extra_gas))
                .and_then(|gas| gas.checked_add(payment.amount_wei))
            else {
                continue;
            };
            if cost <= spare {
                policies.insert(channel.ch.id, policy);
                payments.insert(channel.ch.id, payment);
                extra_wei = extra_wei.max(cost);
            }
        }
        (!payments.is_empty()).then_some(Self {
            executor,
            payments,
            policies,
            extra_wei,
            expires: budget.expires,
            #[cfg(test)]
            slow: None,
        })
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
        key: &PrivateKeySigner,
        chain: u64,
        nonce: u64,
        gas: u64,
        value: U256,
        data: &Bytes,
        price: TxPrice,
        mut manifest: Manifest,
    ) -> GatewayResult<(send::Dispatched, Option<Manifest>)> {
        let pending = &manifest;
        let attempt = send::dispatch_variants(ctx, stats, ready, base, max_block, terms, |r| {
            let channel = r.ch.id;
            let payment = self.payments.get(channel).copied();
            async move {
                let p = payment?;
                if std::time::Instant::now() >= self.expires {
                    return None;
                }
                let total_value = value.checked_add(p.amount_wei)?;
                let gas_limit = gas.checked_add(p.extra_gas)?;
                let executor = self.executor;
                let input = data.clone();
                let key = key.clone();
                let sign_ctx = ctx.clone();
                #[cfg(test)]
                let delay = self.slow == Some(channel);
                let signed = tokio::task::spawn_blocking(move || {
                    #[cfg(test)]
                    if delay {
                        std::thread::sleep(std::time::Duration::from_millis(100));
                    }
                    let wrapped = executeWithTipCall {
                        swapCall: input,
                        recipient: p.recipient,
                        tipWei: p.amount_wei,
                    }
                    .abi_encode();
                    price.sign(
                        &sign_ctx,
                        &key,
                        "Подпись свопа с чаевыми",
                        chain,
                        nonce,
                        gas_limit,
                        (TxKind::Call(executor), total_value, wrapped.into()),
                    )
                })
                .await
                .ok()?
                .ok()?;
                let record = Variant {
                    hash: signed.hash,
                    channel: channel.into(),
                    executor,
                    payee: p.recipient,
                    value: p.amount_wei,
                    planned_cost_usdt: Some(p.max_cost_usdt),
                };
                tip_variants::append(ctx, pending, &record).await.ok()?;
                if std::time::Instant::now() >= self.expires {
                    return None;
                }
                let scope = crate::settings::scope::Scope::Channel(channel.into());
                let (active, recipient) = ctx.settings.channel_payment(&scope)?;
                (std::sync::Arc::ptr_eq(self.policies.get(channel)?, &active)
                    && recipient == p.recipient)
                    .then_some((signed.raw, record))
            }
        })
        .await;
        let (dispatched, records) = match attempt {
            Ok(result) => result,
            Err(e) if e.code == crate::gateway::errors::ErrorCode::ChannelRejected => {
                tip_variants::release_unsent(ctx, &manifest).await?;
                return Err(e);
            }
            Err(e) => return Err(e),
        };
        for record in records {
            manifest.remember(record);
        }
        Ok((dispatched, Some(manifest)))
    }
}

#[cfg(test)]
#[path = "variant_send_tests.rs"]
mod tests;
