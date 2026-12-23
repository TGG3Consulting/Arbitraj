//! Доказательство подписанной котировки Swaap / Renegade в SwapCtx (поля swaap / renegade): исходный calldata (keccak),
//! кошелёк, контракт исполнения (роль), монеты, предельный дебет, минимальный чистый выход, срок. По нему сверяются
//! симуляция до отправки (measure), квитанция после (included) и восстановление после перезапуска (prior() в
//! hashflow/execute.rs).
//! Swaap: контракт исполнения — Vault (docs.swaap.xyz/deployments; Sourcify 42161 0xd315…6293 exact_match «Vault»),
//! событие Swap(bytes32 indexed poolId, address indexed tokenIn, address indexed tokenOut, uint256 amountIn,
//! uint256 amountOut) — ровно одно, монеты и суммы = переводам кошелька. Renegade: ABI Darkpool v2 в официальных
//! источниках нет (docs.renegade.fi addresses v2 — только адреса) — сверка только переводами кошелька и ролью to.
//! Кто вызывает: rfq_api/firm.rs, rfq_api/trade.rs, hashflow/execute.rs, exec/market_receipt.rs.
//! От чего зависит: exec/erc20_measure.rs, exec/signed_call.rs, exec/fill.rs, rfq_api/roles.rs.
//! Настройки: нет.
use super::{Kind, fail, roles::Role};
use crate::{
    gateway::errors::{ErrorCode, GatewayResult},
    venues::bsc_dex::{
        ctx::Ctx,
        exec::{self, fill, signed_call::Erc20Call},
        quote::white_state::Head,
        send::receipt::Receipt,
        wallet,
    },
};
use alloy::{rpc::types::Log, sol_types::SolEvent};
use alloy_primitives::{Address, B256, Bytes, U256, keccak256};
use serde::{Deserialize, Serialize};

alloy::sol! {
    /// Событие Vault Swaap V2 (ABI Sourcify 42161 0xd315a9c38ec871068fec378e4ce78af528c76293).
    interface ISwaapVault {
        event Swap(bytes32 indexed poolId, address indexed tokenIn, address indexed tokenOut, uint256 amountIn, uint256 amountOut);
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub(in crate::venues::bsc_dex) struct Saved {
    pub(super) kind: Kind,
    pub call: Erc20Call,
    pub(super) router: Role,
    pub(super) input: Address,
    pub(super) output: Address,
    /// Предельный дебет входа кошелька (сырые единицы).
    pub(super) amount: U256,
    /// Минимальный чистый выход кошелька (сырые единицы).
    pub(super) minimum: U256,
    pub(super) expiry: u64,
}

impl Saved {
    /// Что делает: запись сделана тем же кошельком в той же сети. Возвращает: да / нет.
    pub(in crate::venues::bsc_dex) fn wallet(&self, c: &Ctx) -> bool {
        c.chain_id() == Some(self.call.chain)
            && wallet::signer::address(c).ok() == Some(self.call.payer)
    }

    /// Что делает: (дебет входа, чистый выход) кошелька по логам. Принимает: логи симуляции или квитанции.
    /// Возвращает: None — суммы вне подписанных пределов, ушла другая монета или событие Swaap не сходится.
    pub(in crate::venues::bsc_dex) fn amounts(&self, logs: &[Log]) -> Option<(U256, U256)> {
        let who = self.call.payer;
        let moved = |a, from, to| fill::moved_logs(logs, a, from, to);
        // Подменённый calldata на закреплённый контракт мог бы увести другую монету с его разрешением (М1 критики).
        let foreign = |l: &Log| {
            l.topic0() == Some(&keccak256("Transfer(address,address,uint256)"))
                && l.topics().get(1) == Some(&who.into_word())
                && l.address() != self.input
                && l.address() != self.output
        };
        if logs.iter().any(foreign) {
            return None;
        }
        let spent = moved(self.input, Some(who), None).checked_sub(moved(self.input, None, Some(who)))?;
        let net = moved(self.output, None, Some(who)).checked_sub(moved(self.output, Some(who), None))?;
        if spent.is_zero() || spent > self.amount || net < self.minimum || net.is_zero() {
            return None;
        }
        if self.kind == Kind::Swaap {
            let mut it = logs.iter().filter(|l| {
                l.address() == self.router.addr && l.topic0() == Some(&ISwaapVault::Swap::SIGNATURE_HASH)
            });
            let e = ISwaapVault::Swap::decode_log_data(&it.next()?.inner.data).ok()?;
            if it.next().is_some()
                || (e.tokenIn, e.tokenOut, e.amountIn, e.amountOut) != (self.input, self.output, spent, net)
            {
                return None;
            }
        }
        Some((spent, net))
    }

    /// Что делает: симуляция отправки calldata кошельком на блоке h (eth_simulateV1). Принимает: блок, calldata.
    /// Возвращает: (дебет, чистый выход, газ). Ошибки: откат, срок, суммы вне пределов — отказ с причиной.
    pub(super) async fn measure(&self, c: &Ctx, h: Head, data: &Bytes) -> GatewayResult<(U256, U256, u64)> {
        let (debit, net, gas, logs) =
            exec::erc20_measure::run(c, h, self.expiry, &self.call, (self.input, self.output), data).await?;
        if self.amounts(&logs) != Some((debit, net)) {
            return Err(fail(c, format!("{}: симуляция не подтвердила суммы и контракт котировки", self.kind.label())));
        }
        Ok((debit, net, gas))
    }

    /// Что делает: квитанция — исходное поручение кошелька в каноническом блоке, код роли тот же, при успехе — суммы в
    /// пределах. Принимает: хеш, nonce, квитанцию. Ошибки: OutcomeUnknown.
    pub(in crate::venues::bsc_dex) async fn included(&self, c: &Ctx, tx: B256, nonce: u64, r: &Receipt) -> GatewayResult<()> {
        let bad = || c.err(ErrorCode::OutcomeUnknown, format!("{}: нет канонического подтверждения поручения и сумм", self.kind.label()));
        self.call.included(c, tx, nonce, r).await?;
        self.router.included(c, tx, r).await.map_err(|_| bad())?;
        if r.status.to::<u64>() == 1 && self.amounts(&r.logs).is_none() {
            return Err(bad());
        }
        Ok(())
    }
}
