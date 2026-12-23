//! Файл: core/types/yield_basis_crypto.rs
//! Что делает: решение 581 (этап 2, YieldBasis) — состояние cryptopool на блоке чтения лесенки: то, что читает его VIEW в
//! _prep_calc и пул в _fee (поколения v2.1.0d и v3.0.0), и у v3.0.0 — готовые значения политики комиссии
//! YBOraclizedPolicy (отчёт Pyth, курс агрегатора, снимок балансов) геттерами того же блока.
//! По нему get_dy (venues/bsc_dex/math/yb_crypto.rs).
//! Кто вызывает: core/types/yield_basis.rs (Preview.crypto), venues/bsc_dex/pools/yield_basis_crypto.rs.
//! От чего зависит: alloy-primitives, serde.
//! Настройки: нет.

use alloy_primitives::{Address, U256};
use serde::{Deserialize, Serialize};

/// cryptopool на блоке: precisions(), balances(0/1), price_scale(), A(), gamma(), D(), рампа
/// (future_A_gamma_time > last_timestamp — D пересчитывается newton_D), packed_fee_params().
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CryptoFacts {
    pub precisions: [U256; 2],
    pub balances: [U256; 2],
    pub price_scale: U256,
    pub a: U256,
    pub gamma: U256,
    pub d: U256,
    pub ramping: bool,
    pub packed_fee: U256,
    /// Чем берётся комиссия (поколение пула).
    #[serde(default)]
    pub fee: Fee,
}
/// Комиссия пула: V2 — _fee v2.1.0d; V3 — _fee v3.0.0 с пределами [MIN_FEE, MAX_FEE] и политикой (None — POLICY не задана).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fee {
    #[default]
    V2,
    V3(Option<Box<Policy>>),
}
/// YBOraclizedPolicy на блоке: is_killed(), config().fee, state() (price_scale, xp, D), cached_A(), get_report() (актив в
/// USD, актив в coin0, возраст отчёта в мкс от времени блока).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Policy {
    /// Контракт политики — его код сверен фоновым чтением (решение 581, Б1); состояние старого вида — 0.
    #[serde(default)]
    pub address: Address,
    pub killed: bool,
    pub base_fee: U256,
    pub capture: U256,
    pub fallback_fee: U256,
    pub relax_time: U256,
    pub price_scale: U256,
    pub xp: [U256; 2],
    pub d: U256,
    pub cached_a: U256,
    pub asset_price: U256,
    pub coin0_price: U256,
    pub age_us: U256,
}
