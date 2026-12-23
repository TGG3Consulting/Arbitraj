//! Файл: core/types/yield_basis_virtual.rs
//! Что делает: решение 581 (этап 2, YieldBasis) — состояние VirtualPool на блоке чтения лесенки: AMM (LevState —
//! get_state, price, fee того же блока) и Curve-пул залога (balances(0) — стейбл, balances(1) — актив, totalSupply).
//! По нему математика VirtualPool.vy _calculate (venues/bsc_dex/math/yb_virtual.rs).
//! Кто вызывает: core/types/yield_basis.rs (Preview.virtual_pool), venues/bsc_dex/pools/yield_basis_virtual.rs.
//! От чего зависит: core/types/yield_basis.rs (LevState).
//! Настройки: нет.

use alloy_primitives::U256;
use serde::{Deserialize, Serialize};

use super::yield_basis::LevState;

/// VirtualPool на блоке: AMM и пул залога.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualFacts {
    pub amm: LevState,
    /// POOL.balances(0) — стейбл в Curve-пуле.
    pub stables: U256,
    /// POOL.balances(1) — актив в Curve-пуле.
    pub cryptos: U256,
    /// POOL.totalSupply().
    pub supply: U256,
}
