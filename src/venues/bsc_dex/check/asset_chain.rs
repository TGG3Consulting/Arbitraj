//! Файл: venues/bsc_dex/check/asset_chain.rs
//! Что делает: сеть монеты (Asset.chain) в проверках площадки DEX — PoolCheck, CoinCheck — по правилу core/chain.rs
//! (решение 430): площадка в сети по умолчанию — None (канонический вид, записи и ключи BSC прежние); площадка другой
//! сети (Base, Ethereum) — Some(dex.chain). То же правило, что Ctx::default_chain (ctx_place.rs, settings/dex_key.rs
//! suffix): одна площадка DEX — сеть по умолчанию без чтения настроек.
//! Решение 532: в новой базе сети по умолчанию нет (settings/dex_key.rs suffix_in) — всегда Some(dex.chain).
//! Кто вызывает: check/{hooks_probe, service_tax, native_probe, tax_cycle, taxes, taxes_util}.rs.
//! От чего зависит: ctx.rs, ctx_place.rs (default_chain), core/types (ChainId).
//! Настройки: dex.chain [площадка DEX], dex.default_chain (вся система; только при нескольких площадках DEX).

use crate::core::types::ChainId;

use super::super::ctx::Ctx;

/// Что делает: сеть монеты для Asset.chain проверки.
/// Принимает: окружение площадки.
/// Возвращает: None — сеть по умолчанию; Some(dex.chain) — другая сеть. Сеть не определить (несколько площадок DEX без
/// dex.chain / dex.default_chain — Ctx::default_chain с ошибкой) — None, как до правки: причина «не задана» пишется
/// там, где площадка эти настройки читает.
/// Ошибки: нет.
pub fn of(ctx: &Ctx) -> Option<ChainId> {
    match ctx.default_chain() {
        Ok(false) => ctx.text("dex.chain").ok().map(ChainId),
        _ => None,
    }
}
