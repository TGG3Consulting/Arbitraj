//! Файл: venues/bsc_dex/quote/bound_touch.rs
//! Что делает: решение 602 — счёт леммы 4 (quote/bound_tangent.rs): итог в точке X′ за оптимумом (close), пулы x·y = k
//! (constant) и переводы целых сумм в Decimal со строгой стороной округления.
//! Кто вызывает: quote/bound_tangent.rs.
//! От чего зависит: quote/bound_rate.rs (Ratio, ceil_dec, mul_up), math/{full_math, ten}.rs.
//! Настройки: нет.

use alloy_primitives::U256;
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use super::super::math::full_math::mul_div_up;
use super::super::math::ten;
use super::bound_rate::{Ratio, ceil_dec, mul_up};

/// Выгода пула: строгий верх (≥ 0) и вход / выход в точке X′ (целые токены) — для производных подбора цен.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Touch {
    pub value: Decimal,
    pub x_in: Decimal,
    pub x_out: Decimal,
}

/// На сколько предел цены уходит за оптимум (доля; подбор точки, не порог): сначала теснее, не проверилось — шире.
pub(super) const PAST: [f64; 3] = [1e-9, 1e-6, 1e-3];

pub(super) type Res<T> = Result<T, &'static str>;
pub(super) const BIG: &str = "число верха не помещается";

/// Одна единица токена в целых токенах. Ошибки: decimals > 28.
pub(super) fn unit(d: u8) -> Res<Decimal> {
    if u32::from(d) > Decimal::MAX_SCALE {
        return Err(BIG);
    }
    Ok(Decimal::new(1, u32::from(d)))
}

pub(super) fn add(a: Decimal, b: Decimal) -> Res<Decimal> {
    a.checked_add(b).ok_or(BIG)
}

/// Дробь вниз: ceil_dec минус единица последнего знака, не меньше 0. Ошибки: не помещается.
pub(super) fn floor_dec(r: Ratio) -> Res<Decimal> {
    let c = ceil_dec(r).ok_or(BIG)?;
    Ok((c - Decimal::new(1, c.scale())).max(Decimal::ZERO))
}

/// Дробь с переводом единиц: num·10^a / (den·10^b). Ошибки: переполнение.
pub(super) fn ratio(num: U256, den: U256, a: u8, b: u8) -> Res<Ratio> {
    // Общая степень сокращается: множители меньше.
    let k = a.min(b);
    let up = |v: U256, d: u8| v.checked_mul(ten::pow(u64::from(d - k))).ok_or(BIG);
    let r = Ratio {
        num: up(num, a)?,
        den: up(den, b)?,
    };
    if r.den.is_zero() {
        Err("пустой пул")
    } else {
        Ok(r)
    }
}

/// Итог леммы 4 в точке X′. Принимает: вход вниз и вверх, выход вверх (целые токены), предельный курс вниз, цены.
/// Ошибки: не помещается.
pub(super) fn close(
    (x_in, x_all): (Decimal, Decimal),
    x_out: Decimal,
    m: Decimal,
    (p_out, p_in): (Decimal, Decimal),
) -> Res<Touch> {
    let gain = mul_up(p_out, x_out).ok_or(BIG)?;
    let spent = p_in.checked_mul(x_in).ok_or(BIG)?;
    let slack = (p_in - p_out.checked_mul(m).ok_or(BIG)?).max(Decimal::ZERO);
    let rest = mul_up(slack, x_all).ok_or(BIG)?;
    let v = add(gain - spent, rest)?;
    let v = add(v, Decimal::new(2, v.scale()))?;
    Ok(Touch {
        value: v.max(Decimal::ZERO),
        x_in,
        x_out,
    })
}

/// x·y = k с долей комиссии (fn/fd). Принимает: резервы входа и выхода, долю, decimals, цены. Ошибки: как sup.
pub(super) fn constant(
    (r_in, r_out): (U256, U256),
    (f_n, f_d): (U256, U256),
    (d_in, d_out): (u8, u8),
    p: (Decimal, Decimal),
) -> Res<Touch> {
    let f = |v: U256| f64::from(v);
    let g = f(f_n) / f(f_d);
    // Цена выхода к цене входа, в минимальных единицах.
    let rel = p.0.to_f64().ok_or(BIG)? / p.1.to_f64().ok_or(BIG)?
        * 10f64.powi(i32::from(d_in) - i32::from(d_out));
    let best = ((g * f(r_in) * f(r_out) * rel).sqrt() - f(r_in)) / g;
    if r_in.is_zero() || r_out.is_zero() || !best.is_finite() {
        return Err("пустой пул");
    }
    for past in PAST {
        let x = (best.max(0.0) + f(r_in) * past).ceil() + 2.0;
        let x = U256::from(x.to_u128().ok_or(BIG)?);
        // D = fd·R_i + fn·X; φ̄(X) = fn·X·R_o / D; m = fn·fd·R_i·R_o / D² — двумя дробями.
        let put = f_n.checked_mul(x).ok_or(BIG)?;
        let d = f_d
            .checked_mul(r_in)
            .and_then(|a| a.checked_add(put))
            .ok_or(BIG)?;
        let (a, b) = (
            ratio(f_n.checked_mul(r_out).ok_or(BIG)?, d, d_in, d_out)?,
            ratio(f_d.checked_mul(r_in).ok_or(BIG)?, d, 0, 0)?,
        );
        let m_up = mul_up(ceil_dec(a).ok_or(BIG)?, ceil_dec(b).ok_or(BIG)?).ok_or(BIG)?;
        if mul_up(p.0, m_up).ok_or(BIG)? > p.1 {
            continue;
        }
        let m = floor_dec(a)?.checked_mul(floor_dec(b)?).ok_or(BIG)?;
        let m = (m - Decimal::new(1, m.scale())).max(Decimal::ZERO);
        let out = mul_div_up(put, r_out, d).ok_or(BIG)?;
        let x_out = ceil_dec(ratio(out, U256::from(1u8), 0, d_out)?).ok_or(BIG)?;
        let all = ceil_dec(ratio(x, U256::from(1u8), 0, d_in)?).ok_or(BIG)?;
        return close((all - Decimal::new(1, all.scale()), all), x_out, m, p);
    }
    Err("предел цены не проверяется")
}
