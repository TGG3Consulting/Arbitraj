//! Файл: gateway/full_math.rs
//! Что делает: умножение с делением без переполнения (512-битное промежуточное) с округлением вниз и вверх — общая
//! математика контрактов для ядра и адаптеров (аудит Base/Ethereum 28.11.2026: ядро не импортирует адаптер — правило
//! CLAUDE.md; раньше core/types/uniswap_v1.rs и bancor_v3.rs брали её из venues/bsc_dex/math/full_math.rs). Переполнение
//! результата сверх 256 бит или деление на ноль — None (там контракт откатился бы).
//! Кто вызывает: core/types/uniswap_v1.rs, core/types/bancor_v3.rs, venues/bsc_dex/math/full_math.rs (реэкспорт).
//! От чего зависит: alloy-primitives (U256, U512).
//! Настройки: нет.
//!
//! Источник: FullMath.mulDiv / mulDivRoundingUp —
//! https://github.com/pancakeswap/pancake-v3-contracts/blob/986847948755cba528324d41be19480731c36c2a/projects/v3-core/contracts/libraries/FullMath.sol .

use alloy_primitives::{U256, U512};

/// floor(a·b / d). None — d = 0 или результат больше 2^256 − 1 (FullMath: require).
pub fn mul_div(a: U256, b: U256, d: U256) -> Option<U256> {
    if d.is_zero() {
        return None;
    }
    let r = U512::from(a) * U512::from(b) / U512::from(d);
    narrow(r)
}

/// ceil(a·b / d). None — d = 0 или результат больше 2^256 − 1.
pub fn mul_div_up(a: U256, b: U256, d: U256) -> Option<U256> {
    if d.is_zero() {
        return None;
    }
    let p = U512::from(a) * U512::from(b);
    // Решение 410 (t195): частное и остаток одним делением (div_rem) — раньше `/` и `%` делили дважды.
    let (mut r, rem) = p.div_rem(U512::from(d));
    if !rem.is_zero() {
        r += U512::from(1u8);
    }
    narrow(r)
}

/// 512 бит → 256; None — старшие слова не нули (результат не влезает). Ошибок нет.
pub fn narrow(r: U512) -> Option<U256> {
    let limbs = r.as_limbs();
    if limbs[4..].iter().any(|w| *w != 0) {
        return None;
    }
    Some(U256::from_limbs_slice(&limbs[..4]))
}
