//! Файл: venues/bsc_dex/quote/step_gas.rs
//! Что делает: решение 585 ч. 4 (проект Р3, суд) — газ шага пути в ОДНОМ месте: замер стороны пула (Usable.gas —
//! quote/select.rs, check/state.rs) плюс газ, который зависит от суммы шага. Сейчас такой газ есть только у книги
//! Mangrove (PoolState::Levels: сумма gasreq + offer_gasbase пройденных офферов — quote/levels_pricing.rs gas_of); у всех
//! прочих видов — ровно Usable.gas, как было (сторож — тест ниже и tests/step_gas_guard.rs).
//! Кто вызывает: quote/steps.rs (gas_bnb — котировка), quote/route_gas.rs (path_with — выбор маршрута графа, суммы ещё
//! нет), quote/cycle.rs (газ круга и CycleHop.gas_units), quote/cycle_cost.rs (swap_units цены круга),
//! quote/cycle_scan.rs (units оценки круга).
//! От чего зависит: core/types (PoolState), pools/registry.rs (Entry), quote/{select, levels_pricing}.rs.
use alloy_primitives::{Address, U256};

use super::super::pools::registry::Entry;
use super::select::Usable;
use crate::core::types::PoolState;

/// Газ шага, единиц. Принимает: пул, его допуск стороны, монету входа, сумму входа шага (None — суммы ещё нет:
/// выбор маршрута графа; у книги берётся газ лучшего оффера). Возвращает: Usable.gas + газ офферов книги. Ошибок нет.
pub fn units(e: &Entry, usable: &Usable, token_in: Address, amount: Option<U256>) -> u64 {
    let extra = match &e.pool.state {
        PoolState::Levels(book) => super::levels_pricing::gas_of(book, token_in, amount),
        _ => 0,
    };
    usable.gas.saturating_add(extra)
}
