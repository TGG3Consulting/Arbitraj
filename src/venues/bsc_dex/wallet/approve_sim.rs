//! Файл: venues/bsc_dex/wallet/approve_sim.rs
//! Что делает: решение 605 (суд, вариант Б) — разрешения Permit2 пробного обмена с чтением текущего allowance.
//! Настоящая сделка читает его и так (approve.rs missing: exec/{plan, universal, bundle}.rs) и лишний approve не шлёт, а
//! проба ставила approve всегда (approve.rs all). Токены Doppler (Solady ERC20) дают Permit2 бесконечное разрешение
//! от любого владельца и на approve(Permit2, не максимум) откатываются 0x3f68539a — при dex.approve_unlimited = нет
//! проба продажи не проходила никогда.
//!
//! Approve токена опускается, когда allowance(кошелёк, Permit2) хватает И то же разрешение есть у постороннего адреса —
//! его даёт сам токен. Своё прежнее разрешение кошелька approve из пробы не убирает: по ней меряется газ разрешений
//! (quote/approve_gas.rs measured), а у другого кошелька сделки разрешения может не быть.
//! Размер approve не меняется (решение 586). Сборка плана (exec/plan.rs, bundle.rs) при all_approvals узел не спрашивает.
//! Кто вызывает: check/probe.rs part (проба через Universal Router).
//! От чего зависит: approve.rs (Approval), approve_executor.rs (allowance), node/abi.rs (IERC20).
//! Настройки: dex.permit2 [DEX].

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256, keccak256};

use super::super::ctx::Ctx;
use super::super::node::abi::IERC20;
use super::approve::Approval;
use super::approve_executor::allowance;
use crate::gateway::errors::GatewayResult;

/// Разрешения пробы без тех, что токен даёт сам (см. шапку). Принимает: окружение, id DEX, (токен входа, сумму),
/// кошелёк, вызовы плана. Возвращает: нужные вызовы по порядку; approve не на Permit2 — как есть. Ошибки: узел.
pub async fn needed(
    ctx: &Ctx,
    id: &str,
    (token, amount): (Address, U256),
    wallet: Address,
    mut list: Vec<Approval>,
) -> GatewayResult<Vec<Approval>> {
    let Ok(permit2) = ctx.dex_addr("dex.permit2", id) else { return Ok(list) };
    let own = |(to, data): &Approval| *to == token && IERC20::approveCall::abi_decode(data).is_ok_and(|a| a.spender == permit2);
    if list.iter().any(own) && given(ctx, token, wallet, permit2, amount).await? {
        list.retain(|a| !own(a));
    }
    Ok(list)
}

/// Даёт ли токен разрешение тратящему сам: хватает и у кошелька, и у адреса, который ничего не разрешал. Ошибки: узел.
async fn given(ctx: &Ctx, token: Address, wallet: Address, spender: Address, amount: U256) -> GatewayResult<bool> {
    if allowance(ctx, token, wallet, spender).await? < amount {
        return Ok(false);
    }
    let stranger = Address::from_slice(&keccak256(wallet.as_slice())[12..]);
    Ok(allowance(ctx, token, stranger, spender).await? >= amount)
}
