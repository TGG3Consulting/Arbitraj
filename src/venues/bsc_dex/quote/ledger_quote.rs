//! Файл: venues/bsc_dex/quote/ledger_quote.rs
//! Что делает: решение 580 — ветки потребителей котировки для пары RouterLedger (явные, без `_ =>`): комиссия DEX для
//! формулы по учёту (Н3: dex.v2_fee_pct, а не константа 997/1000), обмен, состояние после обмена и строгий верх отдачи.
//! Математика — math/ledger.rs; потолок выплаты — касса держателя (core/types/pool_ledger.rs).
//! Кто вызывает: quote/pool_quote.rs, quote/pool_after.rs, quote/bound_rate.rs.
//! От чего зависит: math/ledger.rs, math/v2.rs, quote/pool_quote.rs (v2_fee_pct), quote/bound_rate.rs (Ratio).
//! Настройки: dex.v2_fee_pct [DEX вида v2_router_ledger*] (через pool_quote::v2_fee_pct).

use alloy_primitives::{Address, U256};

use crate::core::types::{PoolState, pool_ledger::LedgerState};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::math::swap_cl::Swapped;
use super::super::math::{ledger, v2};
use super::super::pools::registry::Entry;
use super::bound_rate::Ratio;
use super::pool_quote;

/// Доля после комиссии DEX. Принимает: окружение, запись. Ошибки: NotConfigured (dex.v2_fee_pct не задан или вне 0–100%).
pub fn fee(ctx: &Ctx, e: &Entry) -> GatewayResult<(U256, U256)> {
    v2::fee_ratio(pool_quote::v2_fee_pct(ctx, e)?)
        .ok_or_else(|| ctx.not_set("dex.v2_fee_pct", "комиссия пары RouterLedger вне 0–100%"))
}

/// Обмен в паре (pool_quote::swap). Принимает: окружение, запись, состояние, направление, точный вход ли, сумму.
/// Возвращает: обмен. Ошибки: NotConfigured (комиссия), NoRoute (выплата больше кассы держателя, выход 0 — как откат).
pub fn swap(ctx: &Ctx, e: &Entry, s: &LedgerState, zfo: bool, exact_in: bool, amount: U256) -> GatewayResult<Swapped> {
    ledger::swap(s, fee(ctx, e)?, zfo, exact_in, amount).ok_or_else(|| refused(ctx, e))
}

/// Обмен точного входа и состояние пары после него (pool_after::apply). Ошибки — как swap.
pub fn after(ctx: &Ctx, e: &Entry, s: &LedgerState, token_in: Address, amount: U256) -> GatewayResult<(Swapped, PoolState)> {
    ledger::after(s, fee(ctx, e)?, token_in == e.pool.token0, amount)
        .map(|(fill, next)| (fill, PoolState::Ledger(Box::new(next))))
        .ok_or_else(|| refused(ctx, e))
}

/// Строгий верх отдачи (bound_rate::rate): γ·учёт_выхода/учёт_входа; касса стороны выхода пуста — верх 0. Комиссия не
/// задана — без комиссии (верх слабее, но строгий, как у V2). Ошибки (текст): пустой учёт, переполнение.
pub fn bound(ctx: &Ctx, e: &Entry, s: &LedgerState, zfo: bool) -> Result<Ratio, String> {
    let fee = fee(ctx, e).unwrap_or((U256::ONE, U256::ONE));
    let Some((a, b, c, d)) = ledger::bound(s, zfo, fee) else {
        return Ok(Ratio { num: U256::ZERO, den: U256::ONE });
    };
    let num = a.checked_mul(b).ok_or("RouterLedger: переполнение верха")?;
    let den = c.checked_mul(d).ok_or("RouterLedger: переполнение верха")?;
    if den.is_zero() || num.is_zero() {
        return Err("RouterLedger: пустой учёт".into());
    }
    Ok(Ratio { num, den })
}

/// Отказ «как откат контракта». Ошибок нет.
fn refused(ctx: &Ctx, e: &Entry) -> crate::gateway::errors::GatewayError {
    ctx.err(
        ErrorCode::NoRoute,
        format!("{} {}: выплата больше кассы держателя на блоке снимка или выход 0 (RouterLedger, как откат)", e.family.title, e.ticker),
    )
}
