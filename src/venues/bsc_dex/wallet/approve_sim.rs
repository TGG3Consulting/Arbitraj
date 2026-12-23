//! Файл: venues/bsc_dex/wallet/approve_sim.rs
//! Что делает: решение 605 (суд, вариант Б) — разрешения Permit2 пробного обмена с чтением текущего allowance.
//! Настоящая сделка читает его и так (approve.rs missing: exec/{plan, universal, bundle}.rs) и лишний approve не шлёт, а
//! симуляция ставила approve всегда (approve.rs all). Токены Doppler (Solady ERC20) дают Permit2 бесконечное разрешение
//! от любого владельца и на approve(Permit2, не максимум) откатываются 0x3f68539a — при dex.approve_unlimited = нет
//! проба продажи не проходила никогда.
//!
//! Approve токена опускается, когда allowance(кошелёк, Permit2) хватает И то же разрешение есть у постороннего адреса —
//! его даёт сам токен. Своё прежнее разрешение кошелька approve из симуляции не убирает: по ней меряется газ разрешений
//! (quote/approve_gas.rs measured), а у другого кошелька сделки разрешения может не быть.
//! Размер approve не меняется (решение 586).
//! Кто вызывает: exec/plan.rs build при all_approvals (проба пула через Universal Router). Сборка бандла
//! (exec/bundle.rs) при all_approvals узел не спрашивает — там прежний approve.rs all.
//! От чего зависит: approve.rs (all), approve_executor.rs (allowance).
//! Настройки: через approve.rs — dex.approve_unlimited, dex.permit2_expiration_s.

use alloy_primitives::{Address, U256, keccak256};

use super::super::ctx::Ctx;
use super::approve::{self, Approval};
use super::approve_executor::allowance;
use crate::gateway::errors::GatewayResult;

/// Разрешения симуляции (см. шапку). Принимает: токен, кошелёк, (Permit2, Universal Router), сумму, время блока.
/// Возвращает: вызовы по порядку. Ошибки: NotConfigured, BadResponse (см. approve.rs all), узел.
pub async fn all(
    ctx: &Ctx,
    token: Address,
    wallet: Address,
    (permit2, ur): (Address, Address),
    amount: U256,
    now: u64,
) -> GatewayResult<Vec<Approval>> {
    let mut out = approve::all(ctx, token, permit2, ur, amount, now)?;
    if given(ctx, token, wallet, permit2, amount).await? {
        out.retain(|(to, _)| *to != token);
    }
    Ok(out)
}

/// Даёт ли токен разрешение тратящему сам: хватает и у кошелька, и у адреса, который ничего не разрешал. Ошибки: узел.
async fn given(ctx: &Ctx, token: Address, wallet: Address, spender: Address, amount: U256) -> GatewayResult<bool> {
    if allowance(ctx, token, wallet, spender).await? < amount {
        return Ok(false);
    }
    let stranger = Address::from_slice(&keccak256(wallet.as_slice())[12..]);
    Ok(allowance(ctx, token, stranger, spender).await? >= amount)
}
