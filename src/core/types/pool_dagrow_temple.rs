//! Файл: core/types/pool_dagrow_temple.rs
//! Что делает: состояния рынков DAGrow SSP и TempleStableAMMRouter. Вынесено из pool.rs (Н9, решение 585 ч. 4).
//! Кто вызывает: core/types/pool.rs (PoolState::{Dagrow, Temple}), адаптер DEX. От чего зависит: alloy-primitives, serde.
//! Настройки: нет.

use alloy_primitives::{Address, U256};
use serde::{Deserialize, Serialize};

/// DAGrow SSP. Резервы хранятся в 18-разрядных единицах контракта, балансы — в исходных ERC20.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DagrowState {
    pub pool: Address,
    pub stable: Address,
    pub dagr: Address,
    pub payer: Address,
    pub reserves: [U256; 2],
    pub balances: [U256; 2],
    pub stable_scale: U256,
    /// Bps по результату verifySwap указанного payer отдельно для покупки и продажи.
    pub fees: [Option<u16>; 2],
}

/// TempleStableAMMRouter. Порядок резервов — TEMPLE, зарегистрированный стейбл.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TempleState {
    pub pair: Address,
    pub router: Address,
    pub temple: Address,
    pub stable: Address,
    pub defend: Address,
    pub reserves: [U256; 2],
    pub balances: [U256; 2],
    pub ratio: Option<[U256; 2]>,
    pub defense_balance: U256,
    pub amm_authorized: bool,
}
