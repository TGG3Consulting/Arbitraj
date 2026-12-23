//! Файл: venues/bsc_dex/math/yb_crypto.rs
//! Что делает: решение 581 (этап 2, YieldBasis) — get_dy cryptopool поколений v2.1.0d и v3.0.0. Пул v2.1.0d (sourcify,
//! рынок 0xd9ff…8373) зовёт VIEW 0x3504…d31f = TwocryptoView.vy curvefi/twocrypto-ng@66a3178 (сборка vyper 0.4.3
//! --optimize gas здесь — keccak кода совпал) и MATH 0x7983…2e51 = StableswapMath v0.1.0 (sourcify exact_match); пул v3.0.0
//! (sourcify exact_match, рынок 0x3136…729a) — VIEW 0x1d78…c867 и MATH 0xbfdd…ea13 (v0.1.1), оба sourcify exact_match:
//! get_dy, _get_dy_nofee, _prep_calc, _calc_D_ramp и get_y текстом те же:
//! - _get_dy_nofee (View :212-246): xp[i] += dx; xp = [xp0·prec0, xp1·price_scale·prec1 // 10¹⁸]; y = get_y(A, gamma,
//!   xp, D, j); assert y < xp[j]; dy = xp[j] − y − 1; j > 0 → dy·10¹⁸ // price_scale; dy //= prec[j];
//! - D — D() пула, при рампе (future_A_gamma_time > last_timestamp) — newton_D(A, gamma, xp до обмена) (View :151-168);
//!   v0.1.1 дополнительно откатывает при xp = 0 и перекосе ≥ 10 000 («!balance»);
//! - get_y / newton_D — StableswapMath (A_MULTIPLIER 10⁴, N = 2, 255 итераций, сходимость ±1, иначе откат);
//! - комиссия — _fee(xp после обмена): v2.1.0d — mid_fee, out_fee, fee_gamma из packed_fee_params (:1415-1425); v3.0.0 —
//!   POLICY.get_fee(xp) (math/yb_policy.rs), 0 или нет политики — та же формула; итог в [MIN_FEE 10⁵, MAX_FEE 10¹⁰];
//!   get_dy = dy − fee·dy // 10¹⁰ (View :53-64).
//!
//! Обычная арифметика vyper — checked → None (откат); unsafe_div — деление на 0 даёт 0.
//! Кто вызывает: pools/yield_basis_crypto.rs, quote/yb_virtual_quote.rs; тесты (tests/qpause_581_yb_crypto.rs,
//! tests/qpause_581_yb_v3.rs).
//! От чего зависит: math/yb_policy.rs, core/types/yield_basis_crypto.rs (CryptoFacts, Fee).
//! Настройки: нет (константы — из исходника контракта).

use alloy_primitives::U256;

use crate::core::types::yield_basis_crypto::{CryptoFacts, Fee};

use super::yb_policy;

/// 10^n.
pub(super) fn ten(n: u8) -> U256 {
    U256::from(10u8).pow(U256::from(n))
}

/// a·b (checked).
pub(super) fn mul(a: U256, b: U256) -> Option<U256> {
    a.checked_mul(b)
}

/// StableswapMath.get_y(A, gamma, xp, D, i): новый xp[i]. None — откат или нет сходимости.
fn get_y(a: U256, xp: [U256; 2], d: U256, i: usize) -> Option<U256> {
    let ann = mul(a, U256::from(2u8))?;
    let x = xp[1 - i];
    let s = x;
    let c = mul(d, d)?.checked_div(mul(x, U256::from(2u8))?)?;
    let c = mul(mul(c, d)?, ten(4))?.checked_div(mul(ann, U256::from(2u8))?)?;
    let b = s.checked_add(mul(d, ten(4))?.checked_div(ann)?)?;
    let mut y = d;
    for _ in 0..255 {
        let prev = y;
        let den = mul(y, U256::from(2u8))?.checked_add(b)?.checked_sub(d)?;
        y = mul(y, y)?.checked_add(c)?.checked_div(den)?;
        if y.abs_diff(prev) <= U256::ONE {
            return Some(y);
        }
    }
    None
}

/// StableswapMath.newton_D(A, gamma, xp, 0). None — откат или нет сходимости.
pub fn newton_d(a: U256, xp: [U256; 2]) -> Option<U256> {
    let s = xp[0].checked_add(xp[1])?;
    if s.is_zero() {
        return Some(U256::ZERO);
    }
    let (ann, n4) = (mul(a, U256::from(2u8))?, ten(4));
    let mut d = s;
    for _ in 0..255 {
        let mut dp = d;
        for x in xp {
            dp = mul(dp, d)?.checked_div(x)?;
        }
        dp /= U256::from(4u8);
        let prev = d;
        let num = mul((mul(ann, s)? / n4).checked_add(mul(dp, U256::from(2u8))?)?, d)?;
        let den = (mul(ann.checked_sub(n4)?, d)? / n4).checked_add(mul(U256::from(3u8), dp)?)?;
        d = num.checked_div(den)?;
        if d.abs_diff(prev) <= U256::ONE {
            return Some(d);
        }
    }
    None
}

/// Своя формула _fee(xp) пула (mid/out/fee_gamma, единицы 10¹⁰). None — откат.
fn native_fee(packed: U256, xp: [U256; 2]) -> Option<U256> {
    let mask = U256::from(u64::MAX);
    let (mid, out, gamma) = ((packed >> 128usize) & mask, (packed >> 64usize) & mask, packed & mask);
    let e = ten(18);
    let sum = xp[0].checked_add(xp[1])?;
    let b = mul(mul(mul(e, U256::from(4u8))?, xp[0])?.checked_div(sum)?, xp[1])?.checked_div(sum)?;
    let gb = mul(gamma, b)?;
    let b = gb.checked_div((gb / e).checked_add(e)?.checked_sub(b)?)?;
    Some(mul(mid, b)?.checked_add(mul(out, e.checked_sub(b)?)?)? / e)
}

/// _fee(xp) пула после обмена (единицы 10¹⁰) по поколению. None — откат.
pub fn fee(c: &CryptoFacts, xp: [U256; 2]) -> Option<U256> {
    let Fee::V3(policy) = &c.fee else {
        return native_fee(c.packed_fee, xp);
    };
    let set = match policy {
        Some(p) => yb_policy::get_fee(p, c.d, xp)?,
        None => U256::ZERO,
    };
    let raw = if set.is_zero() { native_fee(c.packed_fee, xp)? } else { set };
    Some(raw.clamp(ten(5), ten(10)))
}

/// StableswapMath v0.1.1 (v3.0.0), newton_D: обе части > 0 и перекос < 10 000.
fn balanced(xp: [U256; 2]) -> bool {
    let (lo, hi) = (xp[0].min(xp[1]), xp[0].max(xp[1]));
    hi.checked_div(lo).is_some_and(|r| r < ten(4))
}

/// get_dy(i, 1 − i, dx) cryptopool. None — откат (контракт), i > 1, dx 0.
pub fn get_dy(c: &CryptoFacts, i: usize, dx: U256) -> Option<U256> {
    if i > 1 || dx.is_zero() {
        return None;
    }
    let (e, j, p) = (ten(18), 1 - i, c.precisions);
    let scale = |x: [U256; 2]| -> Option<[U256; 2]> {
        Some([mul(x[0], p[0])?, mul(mul(x[1], c.price_scale)?, p[1])? / e])
    };
    let d = if c.ramping {
        let xp = scale(c.balances)?;
        if c.fee != Fee::V2 && !balanced(xp) {
            return None;
        }
        newton_d(c.a, xp)?
    } else {
        c.d
    };
    let mut x = c.balances;
    x[i] = x[i].checked_add(dx)?;
    let mut xp = scale(x)?;
    let y = get_y(c.a, xp, d, j)?;
    if y >= xp[j] {
        return None;
    }
    let mut dy = xp[j] - y - U256::ONE;
    xp[j] = y;
    if j > 0 {
        dy = mul(dy, e)?.checked_div(c.price_scale)?;
    }
    dy = dy.checked_div(p[j])?;
    dy.checked_sub(mul(fee(c, xp)?, dy)? / ten(10))
}
