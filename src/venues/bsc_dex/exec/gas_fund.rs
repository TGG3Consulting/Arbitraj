//! Файл: venues/bsc_dex/exec/gas_fund.rs
//! Что делает: решение 247, п. З (Тигран 10.11: согласовано; независимое ревью: продажа ТОКЕНА без монеты газа на газ —
//! проверка резерва была только у нативной монеты, exec/native.rs reserve_ok) — перед отправкой любой транзакции
//! кошелька (обмен, разрешение, перевод, отмена) монета газа кошелька (dex.gas_ticker: BNB на BSC, ETH на Base и
//! Ethereum) сверяется с её полной стоимостью: value + лимит газа × цена газа (те же, что уйдут в транзакцию:
//! exec/txs.rs) + чаевые (сумма + газ их перевода) + надбавка OP Stack (у Base — L1 data fee и operator fee, extra от
//! вызывающего). Не хватает — отказ до отправки с понятной причиной (InsufficientBalance: «на газ нужно N <монета газа>,
//! на кошельке M — пополните»), транзакция не уходит.
//! Резерв risk.min_bnb_balance: у legacy (BSC) здесь не проверяется — он про продажу самой нативной монеты (native.rs
//! reserve_ok); при строгом типе 2 (send/gas_mode.rs strict_type2) перевод или продажа нативной монеты (value > 0)
//! прибавляют резерв к нужной сумме (add_native_reserve).
//! Решение 435 (433-д): цена газа здесь — потолок цены транзакции (send/tx_price.rs cap): legacy — gasPrice (как было),
//! тип 2 — maxFeePerGas (EIP-1559: баланс отправителя обязан покрывать gas_limit × max_fee_per_gas + value).
//! Решение 437 (2): у eip1559_l1 предпроверка остаётся по maxFeePerGas × весь лимит газа (не по разбиению L2/L1):
//! это предел списания при проверке узлом — nitro-geth core/state_transition.go:474-480 (buyGas: balanceCheck =
//! GasLimit × GasFeeCap + Value), а не фактическая плата.
//! OP Stack (dex.gas_mode = op_stack_eip1559, Base): к потолку цены L2 (gas_limit × maxFeePerGas + value) прибавляется
//! плата L1 за публикацию данных — оракул GasPriceOracle на голове (node/op_fees.rs for_tx; exec/txs.rs считает её при
//! любом источнике лимита газа и передаёт в need); монета газа и резерв — ETH (dex.gas_ticker, risk.min_bnb_balance
//! площадки).
//! Кто вызывает: exec/txs.rs (send), send/cancel.rs (отмена), quote/vista_cash.rs (нативная выплата EtherVista),
//! fermi/execute_submit.rs, tokenlon/routing.rs.
//! От чего зависит: wallet/balances.rs (eth_getBalance), send/gas_mode.rs, gas_ticker.rs (подпись), num.rs.
//! Настройки: risk.min_bnb_balance (add_native_reserve; по площадке, иначе система), dex.gas_mode (строгий тип 2),
//! dex.gas_ticker (подпись).

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::num;
use super::super::wallet::balances;

/// Полная стоимость транзакции, wei: value + цена газа × лимит + чаевые (сумма + цена газа × лимит их перевода).
/// Принимает: value, цену газа, лимит газа, чаевые (сумма wei, лимит газа) или None. Ошибок нет (насыщение).
pub fn need_wei(value: U256, price: U256, gas: u64, tip: Option<(U256, u64)>) -> U256 {
    let base = value.saturating_add(price.saturating_mul(U256::from(gas)));
    tip.map_or(base, |(amount, g)| {
        base.saturating_add(amount)
            .saturating_add(price.saturating_mul(U256::from(g)))
    })
}

/// Что делает: при строгом типе 2 перевод или продажа нативной монеты (value > 0) сохраняют резерв risk.min_bnb_balance —
/// он прибавляется к нужной сумме; иначе (legacy, value = 0) сумма без изменений. Принимает: окружение, value, нужно wei.
/// Возвращает: нужно wei с резервом. Ошибки: NotConfigured (dex.gas_mode, risk.min_bnb_balance), BadResponse (число).
pub fn add_native_reserve(ctx: &Ctx, value: U256, need: U256) -> GatewayResult<U256> {
    if value == U256::ZERO
        || !super::super::send::gas_mode::optional(ctx)?.is_some_and(|m| m.strict_type2())
    {
        return Ok(need);
    }
    // Аудит 28.11.2026: резерв — по площадке (значение площадки, иначе вся система), в монете газа площадки.
    let min = ctx.dec("risk.min_bnb_balance")?;
    let reserve = num::to_units(min, num::BNB_DECIMALS).ok_or_else(|| {
        ctx.err(
            ErrorCode::BadResponse,
            "резерв на газ (risk.min_bnb_balance) не помещается в wei",
        )
    })?;
    Ok(need.saturating_add(reserve))
}

/// Монеты газа кошелька хватает на транзакцию. Принимает: окружение, кошелёк, нужно wei (need_wei). Ошибки:
/// InsufficientBalance (не хватает), BadResponse (число), узел.
pub async fn ensure(ctx: &Ctx, wallet: Address, need: U256) -> GatewayResult<()> {
    checked_balance(ctx, wallet, need).await.map(|_| ())
}

/// The existing balance read also bounds optional tip variants. A channel
/// that cannot be funded can still send the already funded bare swap.
pub(super) async fn checked_balance(
    ctx: &Ctx,
    wallet: Address,
    need: U256,
) -> GatewayResult<Decimal> {
    let ticker = super::super::gas_ticker::sent(ctx)?;
    let need_bnb = num::to_decimal(need, num::BNB_DECIMALS).ok_or_else(|| {
        ctx.err(
            ErrorCode::BadResponse,
            format!("{need} wei не переводится в {ticker}"),
        )
    })?;
    let have = balances::bnb(ctx, wallet).await?;
    if have < need_bnb {
        let why = format!(
            "на газ транзакции нужно {} {ticker} (с суммой и чаевыми), а на кошельке {wallet:#x} только {} {ticker} — \
             пополните {ticker} кошелька, транзакция не отправлена",
            need_bnb.normalize(),
            have.normalize()
        );
        return Err(ctx.err(ErrorCode::InsufficientBalance, why));
    }
    Ok(have)
}
