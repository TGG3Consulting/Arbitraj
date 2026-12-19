//! Файл: venues/bsc_dex/quote/bancor21_quote.rs
//! Что делает: решение 581 (А) — обмен Bancor 2.1 в котировке: сторона с доказанной на этом чтении формулой
//! (BancorLegacyState.exact, pools/bancor_legacy_quotes.rs) — точная формула контракта (math/bancor21.rs) на x ≤ входа
//! последней точки стороны; иначе — хорда лесенки rateByPath (quote/pmm_ladder.rs wallet_amounts), как раньше.
//! В сделке выход Bancor меряется симуляцией кошелька (quote/v2_execution.rs) — формула меняет только начальную сумму.
//! Кто вызывает: quote/pool_quote.rs (swap).
//! От чего зависит: math/bancor21.rs, quote/pmm_ladder.rs, core/types/bancor_legacy.rs.
//! Настройки: нет.

use alloy_primitives::{Address, U256};

use crate::core::types::bancor_legacy::BancorLegacyState;

use super::super::math::bancor21;

/// Вход и выход обмена (см. шапку). Принимает: состояние, токен входа, точный вход (true) или выход, сумму.
/// Возвращает: (вход, выход); None — сумма 0, выше последней точки стороны, токен не пула. Ошибок нет.
pub(super) fn swapped(
    s: &BancorLegacyState,
    token_in: Address,
    exact_in: bool,
    amount: U256,
) -> Option<(U256, U256)> {
    let points = s.points(token_in)?;
    let side = s.tokens.iter().position(|t| *t == token_in)?;
    let (Some(hops), Some(last)) = (bancor21::hops(s, side), points.last()) else {
        return super::pmm_ladder::wallet_amounts(points, exact_in, amount);
    };
    if !s.exact[side] {
        return super::pmm_ladder::wallet_amounts(points, exact_in, amount);
    }
    if amount.is_zero() {
        return None;
    }
    let x = if exact_in {
        (amount <= last.amount_in).then_some(amount)?
    } else {
        bancor21::input_for(&hops, last.amount_in, amount)?
    };
    let y = bancor21::out(&hops, x)?;
    (!y.is_zero()).then_some((x, y))
}
