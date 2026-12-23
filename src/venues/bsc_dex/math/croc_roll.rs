//! Файл: venues/bsc_dex/math/croc_roll.rs
//! Что делает: решение 581 (этап 2, Ambient) — шаг обмена по кривой CrocSwap (CrocSwap-Protocol@d65b20f):
//! SwapCurve.swapToLimit (determineLimit/boundLimit, bookExchFees: calcFeeOverSwap → assimilateLiq → assignFees,
//! swapOverCurve и его проверки «RF»/«RP»/направление цены), CurveRoll (rollFlow, rollPrice, shaveAtBump, deriveImpact,
//! deriveFlowPrice, calcBaseFlowPrice, calcQuoteFlowPrice, signFlow/signFixed с ROUND_PRECISION_WEI = 4, setCurvePos),
//! TickMath.getSqrtRatioAtTick в Q64 = ⌈(Q96 Uniswap) / 2³²⌉ (константы те же, math/tick_math.rs; пределы тиков Croc).
//! Кто вызывает: math/croc_impact.rs.
//! От чего зависит: math/croc_curve.rs, math/croc_impact.rs (Flow, Swap, R, ck, req), math/tick_math.rs.
//! Настройки: нет.

use alloy_primitives::U256;

use super::croc_curve::{
    Curve, MAX_SQRT, MIN_SQRT, active, assimilate, delta_base, delta_quote, div_q64, limit_counter, limit_flows,
    low128, recip_q64, to128, token_precision,
};
use super::croc_impact::{Flow, R, Swap, ck, req};

/// TickMath.MIN_TICK / MAX_TICK Croc.
pub const MIN_TICK: i32 = -665_454;
pub const MAX_TICK: i32 = 831_818;

/// getSqrtRatioAtTick (Q64).
pub fn sqrt_at(tick: i32) -> R<u128> {
    req((MIN_TICK..=MAX_TICK).contains(&tick))?;
    let x96 = ck(super::tick_math::sqrt_ratio_at_tick(tick))?;
    to128((x96 + U256::from(u32::MAX)) >> 32usize)
}

/// getTickAtSqrtRatio (Q64): тот же тик, что Uniswap для цены << 32.
pub fn tick_at(price: u128) -> R<i32> {
    req((MIN_SQRT..MAX_SQRT).contains(&price))?;
    ck(super::tick_math::tick_at_sqrt_ratio(U256::from(price) << 32usize))
}

/// SafeCast.toInt128Sign.
fn signed(v: u128) -> R<i128> {
    i128::try_from(v).map_err(|_| super::croc_impact::Stop::Revert)
}

/// calcBaseFlowPrice.
fn base_flow_price(price: u128, liq: u128, flow: u128, is_buy: bool) -> R<u128> {
    if liq == 0 {
        return Ok(u128::MAX);
    }
    let d = div_q64(flow, liq)?;
    if d > U256::from(u128::MAX) {
        return Ok(u128::MAX);
    }
    let d = low128(d);
    if is_buy {
        return ck(price.checked_add(d));
    }
    if d >= price {
        return Ok(0);
    }
    ck(price.checked_sub(ck(d.checked_add(1))?))
}

/// deriveFlowPrice (с calcQuoteFlowPrice) и пределы MIN/MAX_SQRT_RATIO.
fn flow_price(price: u128, liq: u128, flow: u128, in_base: bool, is_buy: bool) -> R<u128> {
    let p = if in_base {
        base_flow_price(price, liq, flow, is_buy)?
    } else {
        let next = base_flow_price(recip_q64(price)?, liq, flow, !is_buy)?;
        if next == 0 { MAX_SQRT } else { ck(recip_q64(next)?.checked_add(1))? }
    };
    Ok(p.clamp(MIN_SQRT, MAX_SQRT - 1))
}

/// signMagn: (поток, встречный) со знаком.
fn sign(flow: u128, counter: u128, in_base: bool, is_buy: bool) -> R<(i128, i128)> {
    let (f, c) = (signed(flow)?, signed(counter)?);
    Ok(if in_base == is_buy { (f, -c) } else { (-f, c) })
}

/// setCurvePos: (base, quote, остаток) и новая цена.
fn set_pos(c: &mut Curve, s: &Swap, price: u128, flow: i128, counter: i128) -> (i128, i128, u128) {
    let spent = if s.in_base == s.buy { flow } else { -flow };
    let spent = u128::try_from(spent).unwrap_or(0);
    c.price = price;
    let left = s.qty.saturating_sub(spent);
    if s.in_base { (flow, counter, left) } else { (counter, flow, left) }
}

/// rollFlow: весь поток flow на кривой.
fn roll_flow(c: &mut Curve, s: &Swap, flow: u128) -> R<(i128, i128, u128)> {
    let liq = active(c)?;
    let next = flow_price(c.price, liq, flow, s.in_base, s.buy)?;
    let counter = if s.in_base { delta_quote(liq, c.price, next)? } else { delta_base(liq, c.price, next)? };
    let (f, n) = sign(flow, counter, s.in_base, s.buy)?;
    Ok(set_pos(c, s, next, f, ck(n.checked_add(4))?))
}

/// rollPrice: до цены price.
fn roll_price(c: &mut Curve, s: &Swap, price: u128) -> R<(i128, i128, u128)> {
    let liq = active(c)?;
    let (b, q) = (delta_base(liq, c.price, price)?, delta_quote(liq, c.price, price)?);
    let (flow, counter) = if s.in_base { (b, q) } else { (q, b) };
    let (f, n) = sign(flow, counter, s.in_base, s.buy)?;
    Ok(set_pos(c, s, price, ck(f.checked_add(4))?, ck(n.checked_add(4))?))
}

/// shaveAtBump: (base, quote, сжечь из qty).
pub(super) fn shave(c: &mut Curve, s: &Swap) -> R<(i128, i128, u128)> {
    let burn = token_precision(active(c)?, c.price, s.in_base)?;
    req(s.qty > burn)?;
    if s.buy {
        if c.price < MAX_SQRT - 1 {
            c.price += 1;
        }
        return Ok((signed(burn)?, 0, if s.in_base { burn } else { 0 }));
    }
    if c.price > MIN_SQRT {
        c.price -= 1;
    }
    Ok((0, signed(burn)?, if s.in_base { 0 } else { burn }))
}

/// determineLimit (boundLimit + пределы цены).
fn determine_limit(bump: i32, limit: u128, buy: bool) -> R<u128> {
    let b = if bump <= MIN_TICK || bump >= MAX_TICK {
        limit
    } else if buy {
        sqrt_at(bump)?.wrapping_sub(1).min(limit)
    } else {
        sqrt_at(bump)?.max(limit)
    };
    Ok(b.clamp(MIN_SQRT, MAX_SQRT - 1))
}

/// swapToLimit: комиссия и обмен до тика bump; flow копит потоки, s.qty — остаток.
pub(super) fn swap_to_limit(c: &mut Curve, acc: &mut Flow, s: &mut Swap, fee: u16, take: u8, bump: i32) -> R<()> {
    let limit = determine_limit(bump, s.limit, s.buy)?;
    let start = c.price;
    let flow = u(limit_counter(c, s.qty, s.in_base, limit)?);
    let total = flow * U256::from(fee) / U256::from(1_000_000u32);
    let proto = low128(total * U256::from(take) / U256::from(256u16));
    let liq_fee = low128(total).wrapping_sub(proto);
    assimilate(c, liq_fee, s.in_base)?;
    let fees = signed(liq_fee.wrapping_add(proto))?;
    if s.in_base { acc.add(0, fees)? } else { acc.add(fees, 0)? }
    req(if s.buy { limit >= c.price } else { limit <= c.price })?;
    let real = limit_flows(c, s.qty, s.in_base, limit)?;
    let (b, q, left) = if real < s.qty {
        let r = roll_price(c, s, limit)?;
        req(c.price == limit && r.2 > 0)?;
        r
    } else {
        let before = c.price;
        let r = roll_flow(c, s, real)?;
        req(r.2 == 0 && if s.buy { c.price < limit } else { c.price > limit })?;
        req(if s.buy { c.price >= before } else { c.price <= before })?;
        r
    };
    s.qty = left;
    acc.add(b, q)?;
    req(if s.buy { c.price >= start } else { c.price <= start })
}

/// u128 → U256.
fn u(v: u128) -> U256 {
    U256::from(v)
}
