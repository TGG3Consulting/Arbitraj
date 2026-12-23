//! Файл: venues/bsc_dex/exec/executor/entry_module.rs
//! Что делает: шаг BALANCER модулей DEX по адресу dex.router — вынесено из entry.rs (правило 200 строк, Н9 критики
//! 585 ч. 4): адрес закреплённого модуля (pinned_module_target) и шаг оракульных AMM решения 585 ч. 4
//! (contracts/NablaModule.sol, BrownFiModule.sol): poolId BrownFi — пара в младших 160 битах и шаги бинпоиска
//! dex.oracle_amm_search_steps в старших; Nabla — роутер.
//! Кто вызывает: exec/executor/entry.rs (params, supported, fits_ok).
//! От чего зависит: ctx.rs, pools/registry.rs, pools/direct_module.rs, executor/kind.rs.
//! Настройки: dex.router, dex.module_runtime_hashes (через direct_module), dex.oracle_amm_search_steps [DEX].

use alloy_primitives::{Address, B256, U256};

use super::kind::Params;
use crate::venues::bsc_dex::pools::exec_kind::ExecKind;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::venues::bsc_dex::ctx::Ctx;
use crate::venues::bsc_dex::pools::registry::Entry;

/// Что делает: адрес модуля шага, если он задан и его хеш кода закреплён одним значением. Ошибок нет.
pub(super) fn pinned_module_target(ctx: &Ctx, e: &Entry) -> Option<Address> {
    let addr = ctx.dex_addr("dex.router", e.family.id).ok()?;
    (!addr.is_zero() && crate::venues::bsc_dex::pools::direct_module::configured(ctx, e.family.id).is_ok_and(|v| v.len() == 1)).then_some(addr)
}

/// Что делает: шаг BALANCER оракульного AMM (см. шапку). Принимает: окружение, пул, вид шага, адрес пула (у Nabla —
/// роутер), токен входа. Возвращает: параметры шага и модуль. Ошибки: NoRoute — вид шага или токен не тот;
/// NotConfigured — шаги не заданы или вне 1…255, нет dex.router.
pub(super) fn oracle_amm(ctx: &Ctx, e: &Entry, k: ExecKind, pool: Address, token_in: Address) -> GatewayResult<(Params, Address)> {
    if k != ExecKind::Balancer || ![e.pool.token0, e.pool.token1].contains(&token_in) {
        return Err(ctx.err(ErrorCode::NoRoute, "Оракульный AMM: вид шага или валюта входа не совпали с парой"));
    }
    let mut id = U256::from_be_slice(pool.as_slice());
    if e.family.variant.brownfi() {
        let steps = ctx.dex_int("dex.oracle_amm_search_steps", e.family.id)?;
        if steps == 0 || steps > 255 {
            return Err(ctx.err(ErrorCode::NotConfigured, "dex.oracle_amm_search_steps: нужно 1…255"));
        }
        id |= U256::from(steps) << 160;
    }
    let pool_id = B256::from(id.to_be_bytes::<32>());
    Ok((Params::Balancer { pool_id }, ctx.dex_addr("dex.router", e.family.id)?))
}
