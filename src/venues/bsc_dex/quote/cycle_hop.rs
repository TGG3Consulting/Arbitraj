//! Файл: venues/bsc_dex/quote/cycle_hop.rs
//! Что делает: один хоп сигнала цикла (CycleHop — дословно из quote/cycle.rs, Н9 решения 616) и касса держателя выплаты
//! пула учётного роутера (cash_of).
//! Кто вызывает: quote/cycle.rs (сборка сигнала; CycleHop переэкспортирован), quote/cycle_view.rs (через cycle.rs).
//! От чего зависит: core/types (PoolKind, PoolRef, PoolState).
//! Настройки: нет.

use alloy_primitives::Address;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::{PoolKind, PoolRef, PoolState};

/// Один хоп цикла для сигнала/карточки (решение 74): что через какой пул и на каких условиях меняется.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CycleHop {
    /// Номер шага по порядку, с 1.
    pub index: u32,
    /// Вид пула у адаптера (id семейства DEX).
    pub family: String,
    pub kind: PoolKind,
    pub pool: PoolRef,
    pub token_in: Address,
    pub token_out: Address,
    /// Комиссия пула на этом шаге, % (уже в выходе).
    pub fee_pct: Decimal,
    /// Влияние крючка B/C на этом шаге, % (уже в выходе).
    pub hook_pct: Decimal,
    /// Газ обмена в этом пуле (единиц).
    pub gas_units: u64,
    /// Касса держателя выплаты (DexCycleHop.cash_from — решение 616).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cash_from: Option<Address>,
}

/// Касса, из которой пул платит выплату (решение 616). Принимает: состояние пула. Возвращает: держатель кассы учётного
/// роутера; None — пул платит из своих остатков. Ошибок нет.
pub(super) fn cash_of(state: &PoolState) -> Option<Address> {
    match state {
        PoolState::Ledger(l) => Some(l.holder),
        _ => None,
    }
}
