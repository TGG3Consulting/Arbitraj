//! Файл: venues/bsc_dex/quote/yb_virtual_quote.rs
//! Что делает: решение 581 (этап 2) — обмен YieldBasis (превью get_dy: роли cryptopool и virtual_pool) в котировке:
//! сторона virtual_pool или cryptopool v2.1.0d, доказанная на этом чтении (Preview.exact, pools/yield_basis_virtual.rs,
//! pools/yield_basis_crypto.rs), — формула VirtualPool (math/yb_virtual.rs) или get_dy cryptopool (math/yb_crypto.rs)
//! на x ≤ входа последней точки; иначе — хорда лесенки (quote/pmm_ladder.rs), как раньше.
//! В сделке выход меряется симуляцией кошелька (quote/v2_execution.rs) — формула меняет только начальную сумму.
//! Кто вызывает: quote/pool_quote.rs (swap).
//! От чего зависит: math/yb_virtual.rs, math/yb_crypto.rs, math/ladder_proof.rs, quote/pmm_ladder.rs, core/types/yield_basis.rs.
//! Настройки: нет.

use alloy_primitives::{Address, U256};

use crate::core::types::yield_basis::Preview;

use super::super::math::{ladder_proof, yb_crypto, yb_virtual};

/// Вход и выход обмена (см. шапку). None — токен не пула, сумма 0 или вне области. Ошибок нет.
pub(super) fn swapped(s: &Preview, token_in: Address, exact_in: bool, amount: U256) -> Option<(U256, U256)> {
    let points = s.points(token_in)?;
    let side = s.coins.iter().position(|c| *c == token_in)?;
    match (&s.virtual_pool, &s.crypto) {
        (Some(v), _) if s.exact[side] => {
            ladder_proof::swapped(points, exact_in, amount, |x| yb_virtual::out(v, side, x))
        }
        // Решение 581 (этап 2): cryptopool v2.1.0d (math/yb_crypto.rs).
        (_, Some(c)) if s.exact[side] => {
            ladder_proof::swapped(points, exact_in, amount, |x| yb_crypto::get_dy(c, side, x))
        }
        _ => super::pmm_ladder::wallet_amounts(points, exact_in, amount),
    }
}
