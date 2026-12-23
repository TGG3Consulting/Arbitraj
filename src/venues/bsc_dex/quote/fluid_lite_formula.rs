//! Файл: venues/bsc_dex/quote/fluid_lite_formula.rs
//! Что делает: решение 581 (этап 2) — обмен Fluid DEX Lite в котировке: сторона, доказанная на этом чтении
//! (State.exact, pools/fluid_lite_proof.rs), — _swapIn контракта (math/fluid_lite_swap.rs) на x ≤ входа последней точки;
//! иначе — лесенка, как раньше (перенесено из quote/pool_quote.rs без изменений: вход меньше первой точки — нет
//! котировки, малый точный выход — первая точка, дальше хорда quote/pmm_ladder.rs).
//! Кто вызывает: quote/pool_quote.rs (swap).
//! От чего зависит: math/fluid_lite_swap.rs, math/ladder_proof.rs, quote/pmm_ladder.rs, core/types/fluid_dex_lite.rs.
//! Настройки: нет.

use alloy_primitives::{Address, U256};

use crate::core::types::fluid_dex_lite::State;

use super::super::math::{fluid_lite_swap, ladder_proof};

/// Вход и выход обмена (см. шапку). None — нет котировки. Ошибок нет.
pub(super) fn swapped(s: &State, token_in: Address, exact_in: bool, amount: U256) -> Option<(U256, U256)> {
    let points = s.points(token_in)?;
    let first = points.first()?;
    if amount.is_zero() || (exact_in && amount < first.amount_in) {
        return None;
    }
    let side = s.side(token_in)?;
    if let Some(f) = s.formula.as_ref().filter(|_| s.exact[side]) {
        return ladder_proof::swapped(points, exact_in, amount, |x| fluid_lite_swap::swap_in(f, side == 0, x));
    }
    if !exact_in && amount <= first.amount_out {
        return Some((first.amount_in, first.amount_out));
    }
    super::pmm_ladder::wallet_amounts(points, exact_in, amount)
}
