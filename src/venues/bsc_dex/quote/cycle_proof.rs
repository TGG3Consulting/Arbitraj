//! Файл: venues/bsc_dex/quote/cycle_proof.rs
//! Что делает: решение 603 (t159 рев.1, теорема 6) — может ли ядро доказывать верх цикла DEX ↔ DEX по секущим уже
//! посчитанных точек: все ноги — из белого списка (bound_gas.rs white) и каждый пул один раз ⇒ выход цикла без комиссии
//! займа F(x) вогнут и не убывает, а целая модель бота отстаёт от него не больше чем на slack:
//!   slack = Σ_ног δ·Π(курсы ног дальше), δ = шагов·(2 единицы выхода + 2 единицы входа по курсу + сдвиг цены на 1).
//! Нога вне списка, повтор пула или переполнение — None: верх не строится, подбор прежний.
//! Кто вызывает: quote/cycle_cost.rs (quote).
//! От чего зависит: quote/{bound_gas, bound_rate, route_calc}.rs, pools/registry.rs (shares_liquidity), math/full_math.rs, core/types.
//! Настройки: size.bound_mode (только наличие); через bound_rate.rs — dex.v2_fee_pct [вид пула V2].

use std::hash::{DefaultHasher, Hash, Hasher};

use alloy_primitives::U256;
use rust_decimal::Decimal;

use crate::core::types::{CycleProof, PoolState};
use crate::settings::read::At;

use super::super::ctx::Ctx;
use super::super::math::full_math::mul_div_up;
use super::super::pools::registry::Entry;
use super::bound_gas::{kind, white};
use super::bound_rate::{Ratio, ceil_dec, mul_up, pow10, rate};
use super::route_calc::Leg;

/// Что делает: признак верха для ядра — только при заданной size.bound_mode (не задана — ни одной операции сверх
/// чтения настройки). Принимает: окружение, ноги цикла. Возвращает: как build. Ошибок нет.
pub fn of(ctx: &Ctx, legs: &[Leg]) -> Option<CycleProof> {
    ctx.settings.text("size.bound_mode", At::default()).ok()?;
    build(ctx, legs)
}

/// Что делает: признак и допуск (см. шапку). Принимает: окружение, ноги цикла. Возвращает: CycleProof; None — верх не
/// строится. Ошибок нет.
pub fn build(ctx: &Ctx, legs: &[Leg]) -> Option<CycleProof> {
    let twice = |i: usize| {
        legs[i + 1..]
            .iter()
            .any(|b| legs[i].entry.shares_liquidity(&b.entry))
    };
    if legs.is_empty() || (0..legs.len()).any(twice) || !legs.iter().all(|l| white(&l.entry)) {
        return None;
    }
    // Допуск накапливается по ходу: пришедший отставший вход каждая нога переводит своим курсом и добавляет своё.
    let mut slack = Decimal::ZERO;
    let mut stamp = DefaultHasher::new();
    let mut kinds = Vec::new();
    for l in legs {
        let raw = ceil_dec(rate(ctx, &l.entry, l.token_in).ok()?)?;
        let r = mul_up(raw, pow10(i32::from(l.dec_in) - i32::from(l.dec_out))?)?;
        let (unit_in, unit_out) = (pow10(-i32::from(l.dec_in))?, pow10(-i32::from(l.dec_out))?);
        let (steps, shift) = steps(&l.entry, l.token_in == l.entry.pool.token0)?;
        let one = unit_out
            .checked_mul(shift.checked_add(Decimal::TWO)?)?
            .checked_add(mul_up(r, unit_in)?.checked_mul(Decimal::TWO)?)?;
        slack = mul_up(slack, r)?.checked_add(mul_up(one, Decimal::from(steps))?)?;
        l.entry.state_gen.hash(&mut stamp);
        kinds.push(kind(&l.entry));
    }
    kinds.sort_unstable();
    kinds.dedup();
    Some(CycleProof {
        slack,
        stamp: stamp.finish(),
        kinds,
    })
}

/// Предел шагов обмена и сдвиг выхода (единиц) от одной единицы √P. None — нет карты тиков, переполнение.
fn steps(e: &Entry, zfo: bool) -> Option<(usize, Decimal)> {
    let (sqrt, liquidity) = match &e.pool.state {
        PoolState::V3 {
            sqrt_price_x96,
            liquidity,
            ..
        } => (*sqrt_price_x96, *liquidity),
        PoolState::Algebra {
            sqrt_price_x96,
            liquidity,
            ..
        } => (*sqrt_price_x96, *liquidity),
        _ => return Some((1, Decimal::ZERO)),
    };
    let m = e.ticks.as_ref()?;
    let words = usize::try_from(i32::from(m.words.1) - i32::from(m.words.0) + 2).ok()?;
    // Активная ликвидность нигде не больше текущей плюс все изменения на тиках.
    let mut most = U256::from(liquidity);
    for t in m.ticks.values() {
        most = most.checked_add(U256::from(t.net.unsigned_abs()))?;
    }
    let q96 = U256::from(1u8) << 96;
    let shift = if zfo {
        most / q96
    } else {
        // Цена при обратном обмене растёт — сдвиг наибольший в начале.
        mul_div_up(most, q96, sqrt)? / sqrt
    };
    let shift = ceil_dec(Ratio {
        num: shift + U256::from(1u8),
        den: U256::from(1u8),
    })?;
    Some((m.ticks.len() + words, shift))
}
