//! Файл: venues/bsc_dex/module_pin.rs.
//! Что делает: правило списка dex.module_runtime_hashes для подписанного поручения прямого модуля
//! (TASKS, аудит settle-pools-fix4 вопрос 1, вариант «б»; суд по критике хвостов — вариант 2).
//! Расчёт котировки без блока идёт с заготовкой UNVERIFIED при любом числе хешей — DEX со списком сборок остаются
//! видны в поиске. В поручение (план сделки, проба) идёт только хеш, проверенный по коду модуля на блоке
//! (direct_module::verified_hash → check_module): заготовка и хеш не из списка — отказ (signed).
//! Кто вызывает: exec (Fluid DEX Lite, LLAMMA, Mooniswap, Motoswap), check/market_probe.rs.
use super::ctx::Ctx;
use super::pools::direct_module;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use alloy_primitives::B256;

/// Хеш условий, ещё не проверенный по коду модуля на блоке: только для расчёта, в поручение не идёт.
pub const UNVERIFIED: B256 = B256::ZERO;

/// Хеш, который можно подписать. Принимает: список dex.module_runtime_hashes, хеш условий.
/// Возвращает: хеш, если он не заготовка и есть в списке; иначе None.
pub fn signable(hashes: &[B256], hash: B256) -> Option<B256> {
    (hash != UNVERIFIED && hashes.contains(&hash)).then_some(hash)
}

/// Хеш для поручения. Принимает: окружение, id DEX, хеш условий (из check_module на блоке).
/// Возвращает: хеш; заготовка или хеш не из списка — NoRoute.
pub fn signed(ctx: &Ctx, id: &str, hash: B256) -> GatewayResult<B256> {
    let hashes = direct_module::configured(ctx, id)?;
    signable(&hashes, hash).ok_or_else(|| {
        ctx.err(
            ErrorCode::NoRoute,
            format!("dex.module_runtime_hashes [dex:{id}]: в поручение — только хеш, проверенный по коду модуля на блоке"),
        )
    })
}

#[cfg(test)]
#[path = "module_pin_tests.rs"]
mod tests;
