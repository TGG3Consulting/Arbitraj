//! Файл: venues/bsc_dex/math/yb_crypto.rs
//! Что делает: решение 581 (этап 2, YieldBasis) — get_dy cryptopool поколения v2.1.0d: пул Twocrypto (sourcify,
//! рынок 0xd9ff…8373) зовёт VIEW 0x3504…d31f = TwocryptoView.vy curvefi/twocrypto-ng@66a3178 (сборка vyper 0.4.3
//! --optimize gas здесь — keccak кода совпал) и MATH 0x7983…2e51 = StableswapMath v0.1.0 (sourcify exact_match):
//! - _get_dy_nofee (View :212-246): xp[i] += dx; xp = [xp0·prec0, xp1·price_scale·prec1 // 10¹⁸]; y = get_y(A, gamma,
//!   xp, D, j); assert y < xp[j]; dy = xp[j] − y − 1; j > 0 → dy·10¹⁸ // price_scale; dy //= prec[j];
//! - D — D() пула, при рампе (future_A_gamma_time > last_timestamp) — newton_D(A, gamma, xp до обмена) (View :151-168);
//! - get_y / newton_D — StableswapMath (A_MULTIPLIER 10⁴, N = 2, 255 итераций, сходимость ±1, иначе откат);
//! - комиссия — _fee(xp после обмена) пула v2.1.0d (mid_fee, out_fee, fee_gamma из packed_fee_params, :1415-1425);
//!   get_dy = dy − fee·dy // 10¹⁰ (View :53-64).
//!
//! Обычная арифметика vyper — checked → None (откат); unsafe_div — деление на 0 даёт 0.
//! Кто вызывает: pools/yield_basis_crypto.rs, quote/yb_virtual_quote.rs; тесты (tests/qpause_581_yb_crypto.rs).
//! От чего зависит: core/types/yield_basis_crypto.rs (CryptoFacts).
//! Настройки: нет (константы — из исходника контракта).

use alloy_primitives::U256;

use crate::core::types::yield_basis_crypto::CryptoFacts;

/// 10^n.
fn ten(n: u8) -> U256 {
    U256::from(10u8).pow(U256::from(n))
}

/// a·b (checked).
fn mul(a: U256, b: U256) -> Option<U256> {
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
fn newton_d(a: U256, xp: [U256; 2]) -> Option<U256> {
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

/// _fee(xp) пула v2.1.0d (единицы 10¹⁰). None — откат.
fn fee(packed: U256, xp: [U256; 2]) -> Option<U256> {
    let mask = U256::from(u64::MAX);
    let (mid, out, gamma) = ((packed >> 128usize) & mask, (packed >> 64usize) & mask, packed & mask);
    let e = ten(18);
    let sum = xp[0].checked_add(xp[1])?;
    let b = mul(mul(mul(e, U256::from(4u8))?, xp[0])?.checked_div(sum)?, xp[1])?.checked_div(sum)?;
    let gb = mul(gamma, b)?;
    let b = gb.checked_div((gb / e).checked_add(e)?.checked_sub(b)?)?;
    Some(mul(mid, b)?.checked_add(mul(out, e.checked_sub(b)?)?)? / e)
}

/// get_dy(i, 1 − i, dx) cryptopool v2.1.0d. None — откат (контракт), i > 1, dx 0.
pub fn get_dy(c: &CryptoFacts, i: usize, dx: U256) -> Option<U256> {
    if i > 1 || dx.is_zero() {
        return None;
    }
    let (e, j, p) = (ten(18), 1 - i, c.precisions);
    let scale = |x: [U256; 2]| -> Option<[U256; 2]> {
        Some([mul(x[0], p[0])?, mul(mul(x[1], c.price_scale)?, p[1])? / e])
    };
    let d = if c.ramping { newton_d(c.a, scale(c.balances)?)? } else { c.d };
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
    dy.checked_sub(mul(fee(c.packed_fee, xp)?, dy)? / ten(10))
}
