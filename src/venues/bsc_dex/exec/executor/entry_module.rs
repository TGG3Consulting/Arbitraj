//! Файл: venues/bsc_dex/exec/executor/entry_module.rs
//! Что делает: шаг BALANCER модулей DEX по адресу dex.router — вынесено из entry.rs (правило 200 строк, Н9 критики
//! 585 ч. 4): адрес закреплённого модуля (pinned_module_target) и шаг оракульных AMM решения 585 ч. 4
//! (contracts/NablaModule.sol, BrownFiModule.sol): poolId BrownFi — пара в младших 160 битах и шаги бинпоиска
//! dex.oracle_amm_search_steps в старших; Nabla — роутер.
//! Кто вызывает: exec/executor/entry.rs (params, supported, fits_ok), pools/universe_bancor.rs (pinned).
//! От чего зависит: ctx.rs, pools/registry.rs, pools/direct_module.rs, executor/kind.rs.
//! Настройки: dex.router, dex.module_runtime_hashes (через direct_module), dex.oracle_amm_search_steps [DEX].

use alloy_primitives::{Address, B256, U256};

use super::kind::Params;
use crate::core::types::PoolState;
use crate::venues::bsc_dex::pools::exec_kind::ExecKind;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::venues::bsc_dex::ctx::Ctx;
use crate::venues::bsc_dex::pools::registry::Entry;

/// Что делает: адрес модуля шага, если он задан и его хеш кода закреплён одним значением. Ошибок нет.
pub(super) fn pinned_module_target(ctx: &Ctx, e: &Entry) -> Option<Address> {
    pinned(ctx, e.family.id)
}

/// Что делает: то же по id DEX — для предотбора вселенной (pools/universe_bancor.rs). Ошибок нет.
pub(in crate::venues::bsc_dex) fn pinned(ctx: &Ctx, id: &str) -> Option<Address> {
    let addr = ctx.dex_addr("dex.router", id).ok()?;
    (!addr.is_zero() && crate::venues::bsc_dex::pools::direct_module::configured(ctx, id).is_ok_and(|v| v.len() == 1)).then_some(addr)
}

/// Что делает: шаг модуля вида решения 585 ч. 4 — книги ончейн (poolId — quote/levels_pricing.rs pool_id) и оракульные AMM.
/// None — вид не из них. Ошибки: NotConfigured — нет закреплённого модуля; у оракульных AMM — как oracle_amm.
pub(super) fn step(ctx: &Ctx, e: &Entry, k: ExecKind, pool: Address, token_in: Address) -> Option<GatewayResult<(Params, Address)>> {
    if e.family.variant.oracle_amm() {
        return Some(oracle_amm(ctx, e, k, pool, token_in));
    }
    let PoolState::Levels(b) = &e.pool.state else { return None };
    if k != ExecKind::Balancer || b.side(token_in).is_none() {
        return None;
    }
    let pool_id = crate::venues::bsc_dex::quote::levels_pricing::pool_id(b);
    let none = || ctx.err(ErrorCode::NotConfigured, "Книга: нужен dex.router и один хеш в dex.module_runtime_hashes");
    Some(pinned_module_target(ctx, e).ok_or_else(none).map(|target| (Params::Balancer { pool_id }, target)))
}

/// Что делает: шаг BALANCER оракульного AMM (см. шапку). Принимает: окружение, пул, вид шага, адрес пула (у Nabla —
/// роутер), токен входа. Возвращает: параметры шага и модуль. Ошибки: NoRoute — вид шага или токен не тот;
/// NotConfigured — шаги не заданы или вне 1…255, нет dex.router.
fn oracle_amm(ctx: &Ctx, e: &Entry, k: ExecKind, pool: Address, token_in: Address) -> GatewayResult<(Params, Address)> {
    if k != ExecKind::Balancer || ![e.pool.token0, e.pool.token1].contains(&token_in) {
        return Err(ctx.err(ErrorCode::NoRoute, "Оракульный AMM: вид шага или валюта входа не совпали с парой"));
    }
    let mut id = U256::from_be_slice(pool.as_slice());
    if e.family.variant.brownfi() {
        let steps = crate::venues::bsc_dex::quote::oracle_module::steps(ctx, e.family.id)?;
        id |= U256::from(steps) << 160;
    }
    let pool_id = B256::from(id.to_be_bytes::<32>());
    Ok((Params::Balancer { pool_id }, ctx.dex_addr("dex.router", e.family.id)?))
}
