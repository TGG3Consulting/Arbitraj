//! Файл: venues/bsc_dex/exec/tip_ladder.rs
//! Что делает: решение 643 — чаевые круга DEX ↔ DEX по матрице площадки (Ethereum, Base, Arbitrum), при любом send.tip_mode:
//! процент ступени от чистой прибыли круга без чаевых. Пределы — нижние чаевые режима и send.tip_cap_gwei. Как в BSC
//! (send/matrix_plan.rs): после чаевых осталось бы меньше dex_dex.min_profit_usd — матрица не платится, чаевые нижние. Верхний предел не задан — чаевые нижние. Самоподстройка доли
//! (exec/tip_state.rs) при включённой матрице стоит: не читается и не меняется. send.buy_tip_max_usd — предел покупки, не круга.
//! Ethereum — только пока готов хотя бы один строитель: в открытом канале матрица чаевых не поднимает.
//! Кто вызывает: exec/tip_cycle.rs choose. У BSC (legacy) choose выходит раньше.
//! От чего зависит: settings/venue_tips.rs, closed/{builders, path}.rs, exec/tip_pick.rs, send/tip_mode.rs, num.rs.
//! Настройки: send.tip_matrix_enabled, send.tip_matrix, send.tip_cap_gwei [площадка DEX].

use std::sync::Arc;

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::settings::tip_matrix::Matrix;

use super::super::closed::{builders, path};
use super::super::ctx::Ctx;
use super::super::num;
use super::super::send::tip_mode::TipMode;
use super::tip_pick;

/// Пойдёт ли круг закрытым путём (Ethereum с готовым строителем) и матрица, действующая для него. Матрицы нет — прежний порядок
/// чаевых. Ошибок нет.
pub fn way(ctx: &Ctx) -> (bool, Option<Arc<Matrix>>) {
    let closed = path::choose(ctx, path::Purpose::Cycle).is_some();
    let table = ctx.settings.venue_tips(ctx.place.id).filter(|_| closed || !builders::here(ctx));
    (closed, table)
}

/// Нижние и верхние чаевые, wei за газ. Верхний предел не задан или ниже нижних — равен нижним. Ошибок нет.
pub fn limits(ctx: &Ctx, mode: &TipMode) -> (u128, u128) {
    let floor = mode.base_tip();
    let cap = ctx.dec("send.tip_cap_gwei").ok().and_then(|g| num::to_units(g, 9)).and_then(|v| u128::try_from(v).ok());
    (floor, cap.map_or(floor, |c| c.max(floor)))
}

/// Чаевые за газ. Принимает: матрицу, (нижние, верхние) wei за газ, (прибыль без чаевых, порог) в монете газа, курс монеты газа,
/// газ L2. Ошибки (текст «сделки нет»): как tip_pick.rs bounded.
pub fn pick(table: &Matrix, limits: (u128, u128), profit: (Decimal, Decimal), native: Decimal, gas: u64) -> Result<u128, String> {
    let usd = profit.0.checked_mul(native).map_or(Decimal::ZERO, |p| table.tip_usdt(p));
    let sum = usd.checked_div(native).unwrap_or_default();
    let cap = num::to_decimal(U256::from(limits.1), num::NATIVE_DECIMALS).and_then(|c| c.checked_mul(gas.into()));
    let keeps = cap.map_or(sum, |c| sum.min(c)) <= profit.0 - profit.1;
    tip_pick::bounded(limits, if keeps { sum } else { Decimal::ZERO }, profit, gas)
}
