//! Файл: venues/bsc_dex/quote/cycle_loan.rs
//! Что делает: решение 566 (этап 5 DEX ↔ DEX, 4.4 и 4.6 проекта; стык этапа 6) — займ в котировке цикла режима займа
//! (cycle.flash задан) для подбора размера ядром (core/cycle_plan_flash.rs cap, profit, by_profit):
//! CycleQuote.loan_cap — сколько можно занять базы сейчас (наибольшее «доступно» среди кредиторов dex_dex.lenders, чей
//! контракт не вызывают шаги цикла — flash_pick.rs busy, И4), CycleQuote.loan_fee_base — комиссия займа на этот вход у
//! выбранного кредитора (flash_pick.rs pick: доступно ≥ входа, наименьшая комиссия, округление вверх — И5); решение 603 —
//! и пределы всех принятых (CycleQuote.loan_limits, flash_pick.rs limits). Книга —
//! flash_book.rs на блоке головы (одно чтение на кредитора, токен и блок), кредитор не принят записью — отсеян до
//! «доступно» и выбора (exec/flash/proven.rs, тот же отбор, что у сделки). Режим кошелька — котировка без изменений.
//! Кто вызывает: venue.rs (dex_cycle_quote).
//! От чего зависит: quote/{flash_pick, route_calc}.rs, exec/flash/{mod, proven}.rs, num.rs, core/types.
//! Настройки: dex_dex.lenders (через exec/flash::lenders).

use alloy_primitives::{Address, U256};

use crate::core::types::{CycleQuote, DexCycle};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::exec::flash;
use super::super::node::kept_read;
use super::super::num;
use super::flash_book::Row;
use super::route_calc::Leg;
use super::{Quoting, flash_pick};

/// Что делает: книга займа токена `base` на блоке `at` для расчёта (решение 630): в памяти — сразу; иначе чтение, которое
/// брошенный расчёт не прерывает (node/kept_read.rs), — одно на токен и БЛОК: зависшее чтение старого блока план цикла не
/// ждёт. Ошибки: NotConfigured (dex_dex.lenders), узел.
pub async fn book(ctx: &Ctx, base: Address, at: u64) -> GatewayResult<Vec<Row>> {
    let (c, lenders) = (ctx.clone(), flash::lenders(ctx)?);
    if let Some(rows) = flash::proven::ready(ctx, &lenders, base, at) {
        return Ok(rows);
    }
    let key = (0, format!("{}:{base:#x}:{at}", ctx.place.id));
    let read = async move { flash::proven::book(&c, &lenders, base, at, false).await };
    kept_read::once(ctx, "flash_book", key, read).await
}

/// Что делает: займ в котировке (см. шапку). Принимает: котировку, цикл, ноги, котировку режима кошелька.
/// Возвращает: котировку с loan_cap / loan_fee_base (режим кошелька — как есть). Ошибки: NoRoute — нет кредитора
/// с запасом (причины по строкам), NotConfigured (dex_dex.lenders), StaleData (голова), узел.
pub async fn fill(q: &Quoting, cycle: &DexCycle, legs: &[Leg], mut cq: CycleQuote) -> GatewayResult<CycleQuote> {
    if cycle.flash.is_none() || legs.is_empty() {
        return Ok(cq);
    }
    let ctx = &q.ctx;
    let dec = legs[0].dec_in;
    let (at, _) = q.heads.at(ctx).await?;
    let rows = book(ctx, cycle.base, at).await?;
    let busy = flash_pick::busy(ctx, legs);
    let limits = flash_pick::limits(&rows, &busy);
    let max = limits.last().copied().unwrap_or(U256::ZERO);
    let want = num::to_units(cq.input, dec).unwrap_or(U256::MAX).min(max);
    let p = flash_pick::pick(&rows, want, &busy, &[]).map_err(|w| ctx.err(ErrorCode::NoRoute, w))?;
    let bad = || ctx.err(ErrorCode::BadResponse, "займ не в числах базы");
    cq.loan_fee_base = num::to_decimal(p.fee, dec).ok_or_else(bad)?;
    cq.loan_cap = Some(num::to_decimal(max, dec).ok_or_else(bad)?);
    cq.loan_limits = limits.iter().filter_map(|v| num::to_decimal(*v, dec)).collect();
    Ok(cq)
}
