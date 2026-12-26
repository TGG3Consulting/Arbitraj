//! Файл: venues/bsc_dex/check/loan_probe.rs
//! Что делает: решение 687, дополнение — входная монета пробы у видов, чей обмен идёт через модуль или контракт от самого
//! кошелька (LLAMMA, Mooniswap и 1inch LP, Motoswap, Aqua, Fluid Lite, Ambient, Carbon). До решения проба требовала, чтобы сумма
//! уже лежала на кошельке: без своих crvUSD, WETH или USDC газ и налоги таких пулов не измерялись никогда. Теперь: есть своя —
//! как раньше; нет — перевод из другого пула первым шагом той же симуляции, как у обычных пулов (check/source_uni.rs).
//! Настоящих переводов нет: проба — eth_simulateV1. Carbon с нативной монетой — как раньше, на остатке кошелька.
//! Кто вызывает: check/taxes_one.rs (pick), check/market_probe.rs (own, lent).
//! От чего зависит: check/{source_uni, taxes_util}.rs, exec/mint_club_direct.rs (funded), pools/{carbon, registry}.rs,
//! quote/white_state.rs, node/{call, abi}.rs.
//! Настройки: нет.

use alloy_primitives::{Address, U256};

use crate::core::types::PoolState;
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::exec::mint_club_direct;
use super::super::node::{abi::IERC20, call};
use super::super::pools::registry::{Entry, Registry};
use super::super::pools::{carbon, carbon_quote};
use super::super::quote::white_state::Head;
use super::taxes_util::Sources;

/// Можно ли дать пробе этого пула монету из другого пула (см. шапку). Ошибок нет.
pub(super) fn lent(e: &Entry) -> bool {
    let v = e.family.variant;
    if v.llamma() || v.aqua() || v.fluid_lite() || v.ambient() {
        return true;
    }
    match &e.pool.state {
        PoolState::Motoswap(_) | PoolState::Mooniswap(_) => true,
        PoolState::Carbon(s) => {
            carbon_quote::contracts(s, e.usdt).is_some_and(|(token, _)| token != carbon::NATIVE)
        }
        _ => false,
    }
}

/// Источник входной монеты: кошелёк, если на нём хватает; иначе другой пул. Принимает: окружение, реестр, балансы прохода, пул,
/// кошелёк, проверяемый пул (исключается), сумму, «пул глубокий». Возвращает: адрес; своей и чужой нет — кошелёк (проба
/// назовёт причину сама). Ошибки: узел.
#[allow(clippy::too_many_arguments)]
pub(super) async fn pick(
    ctx: &Ctx,
    reg: &Registry,
    sources: &Sources,
    e: &Entry,
    wallet: Address,
    exclude: Option<Address>,
    need: U256,
    deep: impl Fn(&Entry) -> bool,
) -> GatewayResult<Option<Address>> {
    let ask = [IERC20::balanceOfCall { owner: wallet }];
    let own = call::view_many(ctx, e.usdt, &ask, "latest").await?;
    if own.first().is_some_and(|b| *b >= need) {
        return Ok(Some(wallet));
    }
    let other = super::source_uni::pick(ctx, reg, sources, e.usdt, exclude, need, deep).await?;
    Ok(Some(other.unwrap_or(wallet)))
}

/// Проверка своих средств: нужна, только когда источник — сам кошелёк. Ошибки: NoRoute — на кошельке не хватает; узел.
pub(super) async fn own(
    ctx: &Ctx,
    (wallet, source): (Address, Address),
    token: Address,
    amount: U256,
    head: Head,
) -> GatewayResult<()> {
    if source != wallet {
        return Ok(());
    }
    mint_club_direct::funded(ctx, wallet, token, amount, head).await
}
