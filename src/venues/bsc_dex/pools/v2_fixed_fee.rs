//! Файл: venues/bsc_dex/pools/v2_fixed_fee.rs
//! Что делает: аудит pools g–o, п. 8 — комиссия пары DEX с одной комиссией на всю DEX (dex.v2_fee_source = fixed) в
//! долях 1e-6 (пипсах): dex.v2_fee_pct × 10000. Заменяет зашитые 3000 у WhiteSwap (load.rs) и KEWL (kewl.rs PIPS):
//! значение — из настройки «из кода пары своей DEX», как у остальных V2-форков; проверки WhiteSwap / KEWL по-прежнему
//! требуют dex.v2_fee_source = fixed.
//! Кто вызывает: pools/load.rs (WhiteSwap), pools/kewl.rs (rate), quote/router_pricing.rs (KEWL — через kewl::rate).
//! От чего зависит: ctx.rs.
//! Настройки: dex.v2_fee_source, dex.v2_fee_pct [DEX].

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;

/// Комиссия пары DEX в пипсах. Принимает: окружение, id DEX. Возвращает: dex.v2_fee_pct × 10000. Ошибки: NotConfigured —
/// dex.v2_fee_source не fixed, dex.v2_fee_pct не задана, не целое число пипсов или вне u32 (обрезать нельзя: пара
/// откатит обмен по проверке K).
pub fn pips(ctx: &Ctx, id: &str) -> GatewayResult<u32> {
    if ctx.dex_text("dex.v2_fee_source", id)? != "fixed" {
        return Err(ctx.not_set(
            "dex.v2_fee_source",
            format!("{id}: нужна одна комиссия на всю DEX (dex.v2_fee_source = fixed)"),
        ));
    }
    let pct = ctx.dex_dec("dex.v2_fee_pct", id)?;
    let pips = pct * Decimal::from(10_000u32);
    if pips.fract() != Decimal::ZERO || pips < Decimal::ZERO {
        return Err(ctx.not_set(
            "dex.v2_fee_pct",
            format!("{id}: комиссия {pct}% не в целых долях 1e-6"),
        ));
    }
    pips.to_u32().ok_or_else(|| {
        ctx.not_set(
            "dex.v2_fee_pct",
            format!("{id}: комиссия {pct}% вне диапазона"),
        )
    })
}
