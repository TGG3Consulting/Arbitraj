//! Файл: core/types/yield_basis_crypto.rs
//! Что делает: решение 581 (этап 2, YieldBasis) — состояние cryptopool поколения v2.1.0d (twocrypto-ng, StableswapMath
//! v0.1.0, TwocryptoView 66a3178) на блоке чтения лесенки: то, что читает его VIEW в _prep_calc и пул в _fee.
//! По нему get_dy (venues/bsc_dex/math/yb_crypto.rs).
//! Кто вызывает: core/types/yield_basis.rs (Preview.crypto), venues/bsc_dex/pools/yield_basis_crypto.rs.
//! От чего зависит: alloy-primitives, serde.
//! Настройки: нет.

use alloy_primitives::U256;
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
}
