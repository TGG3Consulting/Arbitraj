//! Файл: venues/bsc_dex/quote/flash_fee.rs
//! Что делает: правило комиссии займа кредитора и её расчёт на сумму (вынесено из quote/flash_book.rs, решение 630).
//! Кто вызывает: quote/flash_book.rs (Fee — оттуда же берут остальные).
//! От чего зависит: alloy_primitives.
//! Настройки: нет.

use alloy_primitives::U256;

/// Правило комиссии кредитора.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fee {
    /// Комиссии нет.
    Zero,
    /// Доля в 1/10 000 (Aave FLASHLOAN_PREMIUM_TOTAL).
    Bps(u128),
    /// Доля в 1e18 (Balancer V2 getFlashLoanFeePercentage).
    Wad(U256),
}

impl Fee {
    /// Что делает: комиссия за сумму займа, округление вверх (не меньше, чем возьмёт кредитор — maxFee, И5). Ошибок нет.
    pub fn of(self, amount: U256) -> U256 {
        let ceil = |num: U256, den: U256| {
            let (q, r) = num.div_rem(den);
            if r.is_zero() { q } else { q + U256::from(1u8) }
        };
        match self {
            Fee::Zero => U256::ZERO,
            Fee::Bps(p) => ceil(amount.saturating_mul(U256::from(p)), U256::from(10_000u64)),
            Fee::Wad(p) => ceil(amount.saturating_mul(p), U256::from(10u64).pow(U256::from(18u64))),
        }
    }
}
