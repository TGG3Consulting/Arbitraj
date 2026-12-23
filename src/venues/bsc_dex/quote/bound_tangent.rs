//! Файл: venues/bsc_dex/quote/bound_tangent.rs
//! Что делает: решение 602 (t159 рев.1, лемма 4) — строгий верх выгоды одного пула при ценах токенов: sup по входу X ≥ 0
//! (цена_выхода·φ̄(X) − цена_входа·X), φ̄ — вещественная модель пула, выход бота φ ≤ φ̄. Цены — в валюте сети за целый
//! токен. Берётся точка X′ НЕ ДО оптимума (предел цены округляется за него), тогда по вогнутости
//!   sup ≤ μ_о·φ̄(X′) − μ_i·X′ + (μ_i − μ_о·m′)·X′, m′ — предельный курс в X′, μ_о·m′ ≤ μ_i (проверяется).
//! - V3 — math/swap_cl.rs swap_to, Algebra — swap_algebra.rs swap_to: целый обмен до предела цены плюс запас на шаг —
//!   2 единицы входа (вход и комиссия округляются по отдельности) и 1 выхода; шагов не больше тиков карты + слов + 1.
//!   Прочитанные слова кончились раньше — дальше котировка бота неисполнима, верх — в крайней точке;
//! - V2 — формула; Solidly волатильный — та же формула без комиссии при цене входа μ_i/γ плюс одна единица входа
//!   (вход после комиссии ≤ γ·X + 1, math/solidly_fee.rs net_in).
//!
//! Числа с плавающей точкой только ПОДБИРАЮТ X′; верность проверяется в целых и Decimal, не вышло — Err (n/a).
//! Кто вызывает: quote/bound_dual.rs, тесты.
//! От чего зависит: math/{swap_cl, swap_algebra, full_math, tick_math, algebra_fee, solidly_fee, v2}.rs,
//! quote/bound_rate.rs (ceil_dec, mul_up), quote/pool_quote.rs (v2_fee_pct, algebra_next).
//! Настройки: dex.v2_fee_pct [вид пула V2].

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::core::types::PoolState;

use super::super::ctx::Ctx;
use super::super::math::full_math::{mul_div, mul_div_up};
use super::super::math::swap_algebra::{self, AlgebraState};
use super::super::math::swap_cl::{self, ClState, Version};
use super::super::math::tick_math::{max_sqrt_ratio, min_sqrt_ratio};
use super::super::math::{algebra_fee, solidly_fee, v2};
use super::super::pools::registry::Entry;
use super::bound_rate::{Ratio, ceil_dec, mul_up};
pub use super::bound_touch::Touch;
use super::bound_touch::{BIG, PAST, Res, add, close, constant, floor_dec, ratio, unit};
use super::pool_quote;

/// Что делает: верх выгоды пула (см. шапку). Принимает: окружение, пул из белого списка (bound_gas.rs white), токен
/// входа, decimals входа и выхода, цену выхода и цену входа (> 0). Возвращает: Touch. Ошибки: текст — верх не строится.
pub fn sup(
    ctx: &Ctx,
    e: &Entry,
    token_in: Address,
    (d_in, d_out): (u8, u8),
    (p_out, p_in): (Decimal, Decimal),
) -> Res<Touch> {
    let zfo = token_in == e.pool.token0;
    let of = |a: U256, b: U256| if zfo { (a, b) } else { (b, a) };
    let one = U256::from(1u8);
    let dec = (d_in, d_out);
    match &e.pool.state {
        PoolState::V2 { reserve0, reserve1 } => {
            let pct = pool_quote::v2_fee_pct(ctx, e).map_err(|_| "комиссия V2 не задана")?;
            let fee = v2::fee_ratio(pct).ok_or("комиссия V2 вне пределов")?;
            constant(of(*reserve0, *reserve1), fee, dec, (p_out, p_in))
        }
        PoolState::Solidly {
            reserve0,
            reserve1,
            fee,
            ..
        } => {
            let (n, d) = solidly_fee::keep_ratio(fee).ok_or("комиссия Solidly вне пределов")?;
            let up = ceil_dec(Ratio { num: d, den: n }).ok_or(BIG)?;
            let p = mul_up(p_in, up).ok_or(BIG)?;
            let mut t = constant(of(*reserve0, *reserve1), (one, one), dec, (p_out, p))?;
            t.value = add(t.value, mul_up(p, unit(d_in)?).ok_or(BIG)?)?;
            Ok(t)
        }
        PoolState::V3 {
            sqrt_price_x96,
            liquidity,
            tick,
        } => {
            let ticks = e.ticks.as_ref().ok_or("нет карты тиков")?;
            let fee = e.pool.fee_pips.ok_or("нет комиссии пула")?;
            let s = ClState {
                sqrt_price: *sqrt_price_x96,
                tick: *tick,
                liquidity: *liquidity,
                fee,
                ticks,
                version: Version::V3,
            };
            let run = |lim| swap_cl::swap_to(&s, zfo, true, U256::MAX >> 56, lim);
            let steps = ticks.ticks.len() + words(ticks.words);
            concentrated(*sqrt_price_x96, zfo, fee, steps, dec, (p_out, p_in), run)
        }
        PoolState::Algebra {
            sqrt_price_x96,
            tick,
            liquidity,
            fee,
            fee_otz,
        } => {
            let ticks = e.ticks.as_ref().ok_or("нет карты тиков")?;
            let fee = algebra_fee::swap_fee(*fee, *fee_otz, zfo);
            let s = AlgebraState {
                sqrt_price: *sqrt_price_x96,
                tick: *tick,
                liquidity: *liquidity,
                fee,
                ticks,
                next: pool_quote::algebra_next(e.family.proto),
            };
            let run = |lim| {
                let (r, end) = swap_algebra::swap_to(&s, zfo, true, U256::MAX >> 56, lim)?;
                let r = swap_cl::Swapped {
                    amount_in: r.amount_in,
                    amount_out: r.amount_out,
                    complete: r.complete,
                };
                Ok((r, end))
            };
            let steps = ticks.ticks.len() + words(ticks.words);
            concentrated(*sqrt_price_x96, zfo, fee, steps, dec, (p_out, p_in), run)
        }
        _ => Err("вид пула не из белого списка"),
    }
}

/// Слов карты + 1 (предел шагов вместе с тиками). Ошибок нет.
fn words((a, b): (i16, i16)) -> usize {
    usize::try_from(i32::from(b) - i32::from(a) + 2).unwrap_or(1)
}

/// Концентрированная ликвидность: обмен до предела цены (см. шапку). Принимает: цену, направление, комиссию (пипсы),
/// предел шагов, decimals, цены, обмен до предела. Ошибки: как sup.
fn concentrated(
    sqrt: U256,
    zfo: bool,
    fee: u32,
    steps: usize,
    (d_in, d_out): (u8, u8),
    p: (Decimal, Decimal),
    run: impl Fn(U256) -> Result<(swap_cl::Swapped, bool), &'static str>,
) -> Res<Touch> {
    let g = 1.0 - f64::from(fee) / 1e6;
    let rel = p.1.to_f64().ok_or(BIG)? / (p.0.to_f64().ok_or(BIG)? * g)
        * 10f64.powi(i32::from(d_out) - i32::from(d_in));
    // Искомый курс «выход за вход» rel; цена пула token1/token0 — rel (zfo) или 1/rel.
    let at = if zfo { rel } else { 1.0 / rel }.sqrt() * 2f64.powi(96);
    if !at.is_finite() || at <= 0.0 {
        return Err("предел цены не вычисляется");
    }
    let (lo, hi) = (
        min_sqrt_ratio() + U256::from(1u8),
        max_sqrt_ratio() - U256::from(1u8),
    );
    for past in PAST {
        let lim = if zfo {
            at * (1.0 - past)
        } else {
            at * (1.0 + past)
        };
        let lim = U256::try_from(lim).map_err(|_| BIG)?.clamp(lo, hi);
        let keep = U256::from(1_000_000u32.saturating_sub(fee));
        // Курс за предел: вверх — для проверки, вниз — для запаса леммы 4.
        let (up, low) = price(lim, zfo, keep, (d_in, d_out))?;
        if mul_up(p.0, up).ok_or(BIG)? > p.1 {
            continue;
        }
        if (zfo && lim >= sqrt) || (!zfo && lim <= sqrt) {
            return Ok(Touch::default());
        }
        let (s, reached) = run(lim)?;
        let n = U256::from(steps);
        let x_out = ceil_dec(ratio(s.amount_out + n, U256::from(1u8), 0, d_out)?).ok_or(BIG)?;
        let less = s.amount_in.saturating_sub(n * U256::from(2u8));
        let x_in = floor_dec(ratio(less, U256::from(1u8), 0, d_in)?)?;
        // Не дошли до предела — слова кончились: выгода на [0, X′] ещё растёт, наибольшая — в X′ (запас не нужен).
        let m = if reached {
            low
        } else {
            p.1.checked_div(p.0).ok_or(BIG)?
        };
        let all = ceil_dec(ratio(s.amount_in, U256::from(1u8), 0, d_in)?).ok_or(BIG)?;
        return close((x_in, all), x_out, m, p);
    }
    Err("предел цены не проверяется")
}

/// Курс «целых токенов выхода за целый токен входа» после комиссии при цене `sqrt`: (вверх, вниз). Ошибки: переполнение.
fn price(sqrt: U256, zfo: bool, keep: U256, (d_in, d_out): (u8, u8)) -> Res<(Decimal, Decimal)> {
    let q96 = U256::from(1u8) << 96;
    let pips = U256::from(1_000_000u32);
    let make = |sq: U256| {
        let (n, d) = if zfo { (sq, q96) } else { (q96, sq) };
        let (n, d) = (
            n.checked_mul(keep).ok_or(BIG)?,
            d.checked_mul(pips).ok_or(BIG)?,
        );
        ratio(n, d, d_in, d_out)
    };
    let (up, down) = (
        mul_div_up(sqrt, sqrt, q96).ok_or(BIG)?,
        mul_div(sqrt, sqrt, q96).ok_or(BIG)?,
    );
    let (hi, lo) = if zfo { (up, down) } else { (down, up) };
    Ok((ceil_dec(make(hi)?).ok_or(BIG)?, floor_dec(make(lo)?)?))
}
