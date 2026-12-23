//! Файл: venues/bsc_dex/quote/ambient_quote.rs
//! Что делает: решение 581 (этап 2) — обмен Ambient в котировке после проверки частичного расхода (quote/pool_quote.rs):
//! сторона, доказанная на этом чтении (State.exact, pools/ambient_formula.rs), — calcImpact формулой
//! (math/croc_impact.rs) на x ≤ входа последней доказанной точки (State.proven); дальше и
//! иначе — хорда лесенки (quote/pmm_ladder.rs), как раньше.
//! Кто вызывает: quote/pool_quote.rs (swap).
//! От чего зависит: math/croc_impact.rs, math/ladder_proof.rs, quote/pmm_ladder.rs, core/types/ambient.rs.
//! Настройки: нет.

use alloy_primitives::U256;

use crate::core::types::{LadderPoint, ambient::State};

use super::super::math::{croc_impact, ladder_proof};

/// Вход и выход обмена стороны side по точкам points (см. шапку). None — нет котировки. Ошибок нет.
pub(super) fn swapped(
    s: &State,
    points: &[LadderPoint],
    side: usize,
    exact_in: bool,
    amount: U256,
) -> Option<(U256, U256)> {
    match s.formula.as_ref().filter(|_| s.exact.get(side).copied().unwrap_or(false)) {
        // Дальше последней доказанной точки (решение 581, Б1) и без ответа формулы — хорда.
        Some(f) => {
            let near = points.get(..s.proven[side])?;
            ladder_proof::swapped(near, exact_in, amount, |x| croc_impact::swap_out(f, side, x).ok())
                .or_else(|| super::pmm_ladder::wallet_amounts(points, exact_in, amount))
        }
        None => super::pmm_ladder::wallet_amounts(points, exact_in, amount),
    }
}
