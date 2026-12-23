//! Файл: venues/bsc_dex/quote/llamma_quote.rs
//! Что делает: решение 581 (этап 2) — обмен LLAMMA в котировке после проверки частичного расхода (quote/pool_quote.rs):
//! сторона, доказанная на этом чтении (State.exact, pools/llamma_formula.rs), — get_dxdy формулой v1
//! (math/llamma_swap.rs) на x ≤ входа последней доказанной точки (State.proven; дальше и без ответа формулы — хорда);
//! иначе — хорда лесенки (quote/pmm_ladder.rs), как раньше.
//! Кто вызывает: quote/pool_quote.rs (swap).
//! От чего зависит: math/llamma_swap.rs, math/ladder_proof.rs, quote/pmm_ladder.rs, core/types/llamma.rs.
//! Настройки: нет.

use alloy_primitives::U256;

use crate::core::types::llamma::State;

use super::super::math::{ladder_proof, llamma_swap};

/// Вход и выход обмена стороны side (см. шапку). None — нет котировки. Ошибок нет.
pub(super) fn swapped(s: &State, side: usize, exact_in: bool, amount: U256) -> Option<(U256, U256)> {
    let points = s.levels.get(side)?;
    match s.formula.as_ref().filter(|_| s.exact[side]) {
        // Дальше последней доказанной точки (П1) и без ответа формулы — хорда, как раньше.
        Some(f) => ladder_proof::swapped(points.get(..s.proven[side])?, exact_in, amount, |x| llamma_swap::get_dy(f, side, x))
            .or_else(|| super::pmm_ladder::wallet_amounts(points, exact_in, amount)),
        None => super::pmm_ladder::wallet_amounts(points, exact_in, amount),
    }
}
