//! Файл: venues/bsc_dex/math/llamma_exp.rs
//! Что делает: решение 581 (этап 2, LLAMMA) — _p_oracle_up(n) контракта (AMM.vy v1 :382-428): BASE_PRICE с
//! ростом ставки × exp(−n · LOG_A_RATIO) по реализации solmate (знаковая арифметика int256 в доп. коде на U256:
//! unsafe_* — по модулю 2²⁵⁶, SDIV — деление с отбрасыванием дробной части к нулю, на 0 — 0; checked — `-n * LOG_A_RATIO`,
//! `x - 2855…900`, convert(int256 → uint256); assert power в пределах и exp_result > 1000). Old (0.3.7 / 0.3.9) — нижний
//! предел power −42139678854452767551, у 0.3.7 нет assert exp_result > 1000; V2 (0.4.3) — snekmate math._wad_exp
//! (сдвиги вправо арифметические, `>> (195 − k)`; x ≤ −41446531673892822313 → 0 → assert > 1000 откатывает).
//! Кто вызывает: math/llamma_swap.rs; тесты (tests/qpause_581_llamma.rs).
//! От чего зависит: math/llamma_v1.rs (base_price, ud), core/types/llamma.rs (Formula).
//! Настройки: нет (константы — из исходника контракта).

use alloy_primitives::U256;

use crate::core::types::llamma::{Formula, Math};

use super::llamma_v1::{base_price, e18, ud};

/// Знак слова int256.
fn neg(v: U256) -> bool {
    v.bit(255)
}

/// Модуль слова int256 (MIN остаётся 2²⁵⁵).
fn abs(v: U256) -> U256 {
    if neg(v) { v.wrapping_neg() } else { v }
}

/// SDIV: к нулю, на 0 — 0.
fn sdiv(a: U256, b: U256) -> U256 {
    let q = ud(abs(a), abs(b));
    if neg(a) != neg(b) { q.wrapping_neg() } else { q }
}

/// int256 из i128.
fn int(v: i128) -> U256 {
    if v < 0 { U256::from(v.unsigned_abs()).wrapping_neg() } else { U256::from(v as u128) }
}

/// Слово из u128 со знаком.
fn c(v: u128) -> U256 {
    U256::from(v)
}

/// a + b, a − b, a · b по модулю 2²⁵⁶.
fn add(a: U256, b: U256) -> U256 {
    a.wrapping_add(b)
}
fn sub(a: U256, b: U256) -> U256 {
    a.wrapping_sub(b)
}
fn mul(a: U256, b: U256) -> U256 {
    a.wrapping_mul(b)
}

/// Проверенное вычитание int256. None — переполнение (откат).
fn checked_sub(a: U256, b: U256) -> Option<U256> {
    let r = a.wrapping_sub(b);
    (neg(a) == neg(b) || neg(r) == neg(a)).then_some(r)
}

/// exp(−n · LOG_A_RATIO) · 10¹⁸ в виде exp_result контракта. None — откат.
pub fn exp_result(f: &Formula, n: i64) -> Option<U256> {
    let log = abs(f.log_a_ratio);
    let log = i128::try_from(log).ok().map(|v| if neg(f.log_a_ratio) { -v } else { v })?;
    let power = i128::from(n).checked_neg()?.checked_mul(log)?;
    if f.math == Math::V2 {
        return wad_exp(power).filter(|r| *r > U256::from(1000u16));
    }
    let min = if matches!(f.math, Math::Old { .. }) { -42_139_678_854_452_767_551 } else { -41_446_531_673_892_821_376 };
    if power <= min || power >= 135_305_999_368_893_231_589 {
        return None;
    }
    let (q96, q95, e) = (U256::ONE << 96, U256::ONE << 95, e18());
    let ln2 = c(54_916_777_467_707_473_351_141_471_128);
    let mut x = sdiv(mul(int(power), q96), e);
    let k = sdiv(add(sdiv(mul(x, q96), ln2), q95), q96);
    x = sub(x, mul(k, ln2));
    let mut y = add(x, c(1_346_386_616_545_796_478_920_950_773_328));
    y = add(sdiv(mul(y, x), q96), c(57_155_421_227_552_351_082_224_309_758_442));
    let mut p = sub(add(y, x), c(94_201_549_194_550_492_254_356_042_504_812));
    p = add(sdiv(mul(p, y), q96), c(28_719_021_644_029_726_153_956_944_680_412_240));
    p = add(mul(p, x), c(4_385_272_521_454_847_904_659_076_985_693_276) << 96);
    let mut q = checked_sub(x, c(2_855_989_394_907_223_263_936_484_059_900))?;
    q = add(sdiv(mul(q, x), q96), c(50_020_603_652_535_783_019_961_831_881_945));
    q = sub(sdiv(mul(q, x), q96), c(533_845_033_583_426_703_283_633_433_725_380));
    q = add(sdiv(mul(q, x), q96), c(3_604_857_256_930_695_427_073_651_918_091_429));
    q = sub(sdiv(mul(q, x), q96), c(14_423_608_567_350_463_180_887_372_962_807_573));
    q = add(sdiv(mul(q, x), q96), c(26_449_188_498_355_588_339_934_803_723_976_023));
    let ratio = sdiv(p, q);
    if neg(ratio) {
        return None;
    }
    let scale = U256::from_limbs([0xee70ef65f9978af3, 0x63c32e5c2f6dc192, 0x29d9dc385, 0]);
    let m = mul(ratio, scale);
    let s = sub(k, U256::from(195u8));
    let r = if neg(s) {
        let by = abs(s);
        if by >= U256::from(256u16) { U256::ZERO } else { m >> by.to::<usize>() }
    } else if s >= U256::from(256u16) {
        U256::ZERO
    } else {
        m << s.to::<usize>()
    };
    let floor = !matches!(f.math, Math::Old { floor: false, .. });
    (!floor || r > U256::from(1000u16)).then_some(r)
}

/// Арифметический сдвиг вправо int256 (floor).
fn sar(v: U256, n: usize) -> U256 {
    if neg(v) { !((!v) >> n) } else { v >> n }
}

/// snekmate math._wad_exp(x) как uint256 (convert: отрицательное — откат). None — откат.
fn wad_exp(power: i128) -> Option<U256> {
    if power <= -41_446_531_673_892_822_313 {
        return Some(U256::ZERO);
    }
    if power >= 135_305_999_368_893_231_589 {
        return None;
    }
    let ln2 = c(54_916_777_467_707_473_351_141_471_128);
    let mut x = sdiv(int(power) << 78usize, U256::from(5u8).pow(U256::from(18u8)));
    let k = sar(add(sdiv(x << 96usize, ln2), U256::ONE << 95usize), 96);
    x = sub(x, mul(k, ln2));
    let y = add(sar(mul(add(x, c(1_346_386_616_545_796_478_920_950_773_328)), x), 96), c(57_155_421_227_552_351_082_224_309_758_442));
    let p = sar(mul(sub(add(y, x), c(94_201_549_194_550_492_254_356_042_504_812)), y), 96);
    let p = add(mul(add(p, c(28_719_021_644_029_726_153_956_944_680_412_240)), x), c(4_385_272_521_454_847_904_659_076_985_693_276) << 96usize);
    let mut q = add(sar(mul(sub(x, c(2_855_989_394_907_223_263_936_484_059_900)), x), 96), c(50_020_603_652_535_783_019_961_831_881_945));
    q = sub(sar(mul(q, x), 96), c(533_845_033_583_426_703_283_633_433_725_380));
    q = add(sar(mul(q, x), 96), c(3_604_857_256_930_695_427_073_651_918_091_429));
    q = sub(sar(mul(q, x), 96), c(14_423_608_567_350_463_180_887_372_962_807_573));
    q = add(sar(mul(q, x), 96), c(26_449_188_498_355_588_339_934_803_723_976_023));
    let scale = U256::from_limbs([0xee70ef65f9978af3, 0x63c32e5c2f6dc192, 0x29d9dc385, 0]);
    let m = mul(sdiv(p, q), scale);
    let sh = sub(U256::from(195u8), k);
    if neg(sh) {
        return None;
    }
    let r = if sh >= U256::from(256u16) { U256::ZERO } else { m >> sh.to::<usize>() };
    (!neg(r)).then_some(r)
}

/// _p_oracle_up(n) на блоке: _base_price · exp_result / 10¹⁸. None — откат.
pub fn p_oracle_up(f: &Formula, n: i64) -> Option<U256> {
    let e = exp_result(f, n)?;
    Some(ud(base_price(f)?.checked_mul(e)?, e18()))
}
