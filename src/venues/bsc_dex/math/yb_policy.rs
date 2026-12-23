//! Файл: venues/bsc_dex/math/yb_policy.rs
//! Что делает: решение 581 (этап 2, YieldBasis cryptopool v3.0.0) — get_fee(xp) политики пула YBOraclizedPolicy.vy
//! (twocrypto-ng@201be44; сборка vyper 0.4.3 здесь совпала с кодом всех четырёх политик до хвоста неизменяемых). Комиссия
//! зависит от суммы и стороны только при свежем отчёте Pyth, иначе — fallback_fee. Перенесено ровно то, от чего зависит
//! сумма: _is_swap, _get_fee (:523-566), _reported_edge (:576-601), _reported_fee (:604-623), _is_corrective (:626-647)
//! и policy_math._get_p (:37-56). Отчёт, курс crvUSD и снимок балансов — готовые значения геттеров политики того же
//! блока (core/types/yield_basis_crypto.rs Policy); EMA и целевая цена (get_price_scale) на комиссию не влияют.
//! Обычная арифметика vyper — checked → None (откат), unsafe_mul — по модулю, unsafe_div — на 0 даёт 0.
//! Кто вызывает: math/yb_crypto.rs (fee).
//! От чего зависит: core/types/yield_basis_crypto.rs (Policy), math/yb_crypto.rs (ten, mul).
//! Настройки: нет (константы — из исходника контракта).

use alloy_primitives::U256;

use crate::core::types::yield_basis_crypto::Policy;

use super::yb_crypto::{mul, ten};

/// policy_math._get_p(xp, D, [A, 0]): dx/dy, 10¹⁸. None — откат.
fn get_p(a: U256, xp: [U256; 2], d: U256) -> Option<U256> {
    let ann = a.wrapping_mul(U256::from(2u8));
    let mut dr = d / U256::from(4u8);
    for x in xp {
        dr = mul(dr, d)?.checked_div(x)?;
    }
    let part = mul(ann, xp[0])? / ten(4);
    let top = part.checked_add(mul(dr, xp[0])?.checked_div(xp[1]).unwrap_or_default())?;
    mul(ten(18), top)?.checked_div(part.checked_add(dr)?)
}

/// _reported_edge: 1 − вход / выход по цене отчёта в единицах 10¹⁰, вверх; 0 — выгоды нет. i — монета входа. None — откат.
fn edge(p: &Policy, xp: [U256; 2], i: usize) -> Option<U256> {
    let o = 1 - i;
    let (mut spent, mut got) = (xp[i].checked_sub(p.xp[i])?, p.xp[o].checked_sub(xp[o])?);
    let side = if i == 1 { &mut spent } else { &mut got };
    *side = mul(*side, p.coin0_price)?.checked_div(p.price_scale)?;
    if spent >= got {
        return Some(U256::ZERO);
    }
    ten(10).checked_sub(mul(spent, ten(10))?.checked_div(got)?)
}

/// _reported_fee: (1 − w)·свежая + w·fallback, w = √(возраст / relax_time). None — откат.
fn reported_fee(p: &Policy, edge: U256) -> Option<U256> {
    let excess = edge - edge.min(p.base_fee);
    let fresh = p.fallback_fee.min(p.base_fee.checked_add(mul(p.capture, excess)? / ten(18))?);
    if p.age_us.is_zero() || fresh == p.fallback_fee {
        return Some(fresh);
    }
    let discount = p.fallback_fee.checked_sub(fresh)?;
    let part = mul(mul(discount, discount)?, p.age_us)?.checked_div(mul(p.relax_time, ten(6))?)?;
    fresh.checked_add(part.root(2))?.checked_add(U256::ONE)
}

/// _is_corrective: предельная цена идёт к отчёту и не проходит его. None — откат.
fn corrective(p: &Policy, xp: [U256; 2], i: usize) -> Option<bool> {
    if xp.iter().any(|x| x.is_zero()) {
        return Some(false);
    }
    let price = |xp| Some(mul(get_p(p.cached_a, xp, p.d)?, p.price_scale)? / ten(18));
    let (before, after) = (price(p.xp)?, price(xp)?);
    Some(if i == 0 { before < after && after <= p.coin0_price } else { before > after && after >= p.coin0_price })
}

/// get_fee(xp) политики (единицы 10¹⁰; 0 — своя комиссия пула). pool_d — D() пула. None — откат.
pub fn get_fee(p: &Policy, pool_d: U256, xp: [U256; 2]) -> Option<U256> {
    if p.killed {
        return Some(U256::ZERO);
    }
    let swap = (xp[0] > p.xp[0] && xp[1] < p.xp[1]) || (xp[0] < p.xp[0] && xp[1] > p.xp[1]);
    let stale = p.asset_price.is_zero() || p.age_us >= mul(p.relax_time, ten(6))?;
    if !swap || stale || p.d.is_zero() || pool_d != p.d || p.coin0_price.is_zero() {
        return Some(p.fallback_fee);
    }
    let i = usize::from(xp[0] <= p.xp[0]);
    let edge = edge(p, xp, i)?;
    if edge.is_zero() {
        return Some(p.fallback_fee);
    }
    let fee = reported_fee(p, edge)?;
    Some(if fee < p.fallback_fee && corrective(p, xp, i)? { fee } else { p.fallback_fee })
}
