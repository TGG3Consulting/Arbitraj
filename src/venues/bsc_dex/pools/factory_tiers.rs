//! Файл: venues/bsc_dex/pools/factory_tiers.rs
//! Что делает: уровни вопросов поиска по фабрике из настроек DEX — dex.v3_fee_tiers (uint24 V3, uint16 Bundles /
//! Antfarm), dex.cl_tick_spacings (int24 Slipstream), dex.pair_lookup_max (Maverick V2). Вынесено из factory_calls.rs
//! (правило 200 строк, Н9 критики 585 ч. 4); пути factory_calls::{tiers, spacings, lookup_max} сохранены реэкспортом.
//! Кто вызывает: factory_calls.rs и через него прочие модули.
//! От чего зависит: ctx.rs.
//! Настройки: dex.v3_fee_tiers, dex.cl_tick_spacings, dex.pair_lookup_max [DEX].

use alloy_primitives::aliases::I24;

use crate::gateway::errors::ErrorCode;

use super::super::ctx::Ctx;

/// Наибольшее uint24 (fee в getPool).
const U24_MAX: u32 = (1 << 24) - 1;

/// Уровни комиссии getPair(a, b, fee) Bundles / Antfarm (uint16 в ABI фабрики, antfarm.rs IFarm) из dex.v3_fee_tiers.
/// Возвращает: список или причину (не задана, не число, больше uint16). Ошибок нет.
pub(super) fn fee_tiers_u16(ctx: &Ctx, id: &str) -> Result<Vec<u16>, String> {
    tiers(ctx, id)?
        .into_iter()
        .map(|v| u16::try_from(v).map_err(|_| format!("dex.v3_fee_tiers: {v} больше uint16 (fee в getPair)")))
        .collect()
}

/// Уровни комиссии V3 этой DEX из dex.v3_fee_tiers (список целых uint24, как fee в getPool).
/// Возвращает: список или текст причины, почему V3 этой DEX по фабрике не ищется. Ошибок нет.
pub fn tiers(ctx: &Ctx, id: &str) -> Result<Vec<u32>, String> {
    let list = match ctx.dex_list("dex.v3_fee_tiers", id) {
        Ok(l) => l,
        Err(e) if e.code == ErrorCode::NotConfigured => {
            return Err("не задана dex.v3_fee_tiers — V3 этой DEX по фабрике не ищется".into());
        }
        Err(e) => return Err(format!("dex.v3_fee_tiers: {}", e.message)),
    };
    if list.is_empty() {
        return Err("dex.v3_fee_tiers пуст — V3 этой DEX по фабрике не ищется".into());
    }
    list.iter()
        .map(|s| match s.trim().parse::<u32>() {
            Ok(v) if v <= U24_MAX => Ok(v),
            _ => Err(format!(
                "dex.v3_fee_tiers: «{s}» — не целое uint24 (fee в getPool) — V3 этой DEX по фабрике не ищется"
            )),
        })
        .collect()
}

/// Уровни tickSpacing Slipstream этой DEX из dex.cl_tick_spacings (список целых int24, как tickSpacing в getPool).
/// Возвращает: список или текст причины, почему Slipstream этой DEX по фабрике не ищется. Ошибок нет.
pub fn spacings(ctx: &Ctx, id: &str) -> Result<Vec<I24>, String> {
    let list = match ctx.dex_list("dex.cl_tick_spacings", id) {
        Ok(l) => l,
        Err(e) if e.code == ErrorCode::NotConfigured => {
            return Err(
                "не задана dex.cl_tick_spacings — Slipstream этой DEX по фабрике не ищется".into(),
            );
        }
        Err(e) => return Err(format!("dex.cl_tick_spacings: {}", e.message)),
    };
    if list.is_empty() {
        return Err("dex.cl_tick_spacings пуст — Slipstream этой DEX по фабрике не ищется".into());
    }
    // int24: −2^23 ..= 2^23 − 1 (ABI int24) — I24::try_from отвергает значение вне диапазона.
    list.iter()
        .map(|s| match s.trim().parse::<i32>().ok().and_then(|v| I24::try_from(v).ok()) {
            Some(v) => Ok(v),
            None => Err(format!(
                "dex.cl_tick_spacings: «{s}» — не целое int24 — Slipstream этой DEX по фабрике не ищется"
            )),
        })
        .collect()
}

/// Предел lookup(tokenA, tokenB, 0, N) Maverick V2 из dex.pair_lookup_max этой DEX. Возвращает: N или текст причины,
/// почему Maverick V2 этой DEX по фабрике не ищется. Ошибок нет.
pub fn lookup_max(ctx: &Ctx, id: &str) -> Result<u32, String> {
    match ctx.dex_int("dex.pair_lookup_max", id) {
        Ok(n) => u32::try_from(n).map_err(|_| "dex.pair_lookup_max слишком велик".to_string()),
        Err(e) if e.code == ErrorCode::NotConfigured => {
            Err("не задана dex.pair_lookup_max — пулы этой DEX по фабрике не ищутся".into())
        }
        Err(e) => Err(format!("dex.pair_lookup_max: {}", e.message)),
    }
}
