//! Файл: venues/bsc_dex/math/croc_curve.rs
//! Что делает: решение 581 (этап 2, Ambient) — порт кривой CrocSwap (CrocSwap-Protocol@d65b20f): FixedPoint (mulQ64,
//! divQ64, recipQ64), CompoundMath (approxSqrtCompound, compoundStack, compoundShrink, compoundDivide, compoundPrice,
//! inflateLiqSeed), CurveMath (activeLiquidity, deltaBase, deltaQuote, reserveAtPrice, calcLimitFlows, calcLimitCounter,
//! invertFlow, priceToTokenPrecision) и CurveAssimilate.assimilateLiq (комиссия в ликвидность).
//! `unchecked` контракта — wrapping, checked и SafeCast — Err(Stop::Revert) (контракт откатился бы).
//! Кто вызывает: math/croc_roll.rs, math/croc_impact.rs.
//! От чего зависит: math/croc_impact.rs (Stop, R, ck, req), alloy-primitives.
//! Настройки: нет (константы — из исходника контракта).

use alloy_primitives::U256;

use super::croc_impact::{R, Stop, ck, req};

/// TickMath.MIN_SQRT_RATIO / MAX_SQRT_RATIO (Q64).
pub const MIN_SQRT: u128 = 65538;
pub const MAX_SQRT: u128 = 21_267_430_153_580_247_136_652_501_917_186_561_138;
const Q48: u128 = 1 << 48;

/// CurveMath.CurveState: priceRoot, ambientSeeds, concLiq, seedDeflator, concGrowth.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Curve {
    pub price: u128,
    pub ambient_seeds: u128,
    pub conc_liq: u128,
    pub seed_deflator: u64,
    pub conc_growth: u64,
}

/// u128 → U256.
pub(super) fn u(v: u128) -> U256 {
    U256::from(v)
}

/// SafeCast.toUint128.
pub(super) fn to128(v: U256) -> R<u128> {
    u128::try_from(v).map_err(|_| Stop::Revert)
}

/// Младшие 128 бит (усечение uint128(...) контракта).
pub(super) fn low128(v: U256) -> u128 {
    let l = v.as_limbs();
    u128::from(l[0]) | (u128::from(l[1]) << 64)
}

/// FixedPoint.mulQ64 (без переполнения: 128 × 128 бит).
fn mul_q64(x: u128, y: u128) -> U256 {
    (u(x) * u(y)) >> 64usize
}

/// FixedPoint.divQ64; деление на 0 — откат.
pub(super) fn div_q64(x: u128, y: u128) -> R<U256> {
    req(y != 0)?;
    Ok((u(x) << 64usize) / u(y))
}

/// FixedPoint.recipQ64: 2¹²⁸ / x ≤ uint128.
pub(super) fn recip_q64(x: u128) -> R<u128> {
    req(x != 0)?;
    to128((U256::ONE << 128usize) / u(x))
}

/// CompoundMath.inflateLiqSeed (насыщение uint128).
fn inflate(seed: u128, growth: u64) -> u128 {
    u128::try_from((u(seed) * u(Q48 + u128::from(growth))) >> 48usize).unwrap_or(u128::MAX)
}

/// CurveMath.activeLiquidity: ambient (inflate) + concLiq, LiquidityMath.addLiq.
pub fn active(c: &Curve) -> R<u128> {
    ck(inflate(c.ambient_seeds, c.seed_deflator).checked_add(c.conc_liq))
}

/// CurveMath.reserveAtPrice.
pub(super) fn reserve_at(liq: u128, price: u128, in_base: bool) -> R<u128> {
    to128(if in_base { mul_q64(liq, price) } else { div_q64(liq, price)? })
}

/// CurveMath.deltaBase.
pub(super) fn delta_base(liq: u128, x: u128, y: u128) -> R<u128> {
    reserve_at(liq, x.abs_diff(y), true)
}

/// CurveMath.calcQuoteDelta (checked 0.8).
fn quote_delta(liq: u128, big: u128, small: u128) -> R<u128> {
    let d = ck(big.checked_sub(small))?;
    let t = ck(div_q64(liq, small)?.checked_mul(u(d)))?;
    to128(ck(t.checked_div(u(big)))?)
}

/// CurveMath.deltaQuote.
pub(super) fn delta_quote(liq: u128, price: u128, limit: u128) -> R<u128> {
    if limit > price { quote_delta(liq, limit, price) } else { quote_delta(liq, price, limit) }
}

/// CurveMath.calcLimitFlows(curve, qty, inBase, limit): min(поток до предела, qty).
pub(super) fn limit_flows(c: &Curve, qty: u128, in_base: bool, limit: u128) -> R<u128> {
    let liq = active(c)?;
    let flow = if in_base { delta_base(liq, c.price, limit)? } else { delta_quote(liq, c.price, limit)? };
    Ok(flow.min(qty))
}

/// CurveMath.invertFlow (unchecked внутри).
fn invert_flow(liq: u128, price: u128, denom: u128, is_buy: bool, in_base: bool) -> R<u128> {
    if liq == 0 {
        return Ok(0);
    }
    let inv = u(reserve_at(liq, price, !in_base)?);
    let init = u(reserve_at(liq, price, in_base)?);
    let end = if is_buy == in_base { init.wrapping_add(u(denom)) } else { init.wrapping_sub(u(denom)) };
    if end.is_zero() {
        return Ok(u128::MAX);
    }
    let e = u(liq) * u(liq) / end;
    to128(if e > inv { e - inv } else { inv - e })
}

/// CurveMath.calcLimitCounter.
pub(super) fn limit_counter(c: &Curve, qty: u128, in_base: bool, limit: u128) -> R<u128> {
    let d = limit_flows(c, qty, in_base, limit)?;
    invert_flow(active(c)?, c.price, d, limit > c.price, in_base)
}

/// CurveMath.priceToTokenPrecision.
pub(super) fn token_precision(liq: u128, price: u128, in_base: bool) -> R<u128> {
    if in_base {
        return Ok((liq >> 64) + 1);
    }
    let step = div_q64(liq, price.wrapping_sub(1))?;
    let start = div_q64(liq, price)?;
    let mask = (U256::ONE << 192usize) - U256::ONE;
    to128((step.wrapping_sub(start) & mask) + U256::ONE)
}

/// CompoundMath.compoundDivide.
fn compound_divide(inflated: u128, seed: u128) -> R<u64> {
    req(inflated >= seed && seed != 0)?;
    let z = ((u(inflated) << 48usize) / u(seed)).wrapping_sub(u(Q48));
    Ok(if z >= u(Q48) { Q48 as u64 } else { z.as_limbs()[0] })
}

/// CompoundMath.approxSqrtCompound.
fn approx_sqrt(x: u64) -> R<u64> {
    req(u128::from(x) < Q48)?;
    let x = u(u128::from(x));
    Ok((x >> 1usize).wrapping_sub(((x * x) >> 48usize) >> 3usize).as_limbs()[0])
}

/// CurveAssimilate.assimilateLiq: комиссия в ликвидность (сдвиг цены, seedDeflator, concGrowth, ambientSeeds).
pub(super) fn assimilate(c: &mut Curve, fees: u128, swap_in_base: bool) -> R<()> {
    let liq = active(c)?;
    if liq == 0 {
        return Ok(());
    }
    let in_base = !swap_in_base;
    let buffer = ck(token_precision(liq, c.price, in_base)?.checked_mul(2))?;
    let to_liq = fees.saturating_sub(buffer);
    let reserve = reserve_at(liq, c.price, in_base)?;
    if reserve == 0 || to_liq > reserve {
        return Ok(());
    }
    let inflator = approx_sqrt(compound_divide(ck(reserve.checked_add(to_liq))?, reserve)?)?;
    req(u128::from(inflator) < Q48)?;
    if inflator == 0 {
        return Ok(());
    }
    let mult = u(Q48 + u128::from(inflator));
    c.price = if in_base {
        to128((u(c.price).wrapping_mul(mult) >> 48usize).wrapping_add(U256::ONE))?
    } else {
        low128((u(c.price) << 48usize) / mult)
    };
    let stack = ((u(Q48 + u128::from(c.seed_deflator)) * mult) >> 48usize).wrapping_sub(u(Q48));
    c.seed_deflator = if stack >= U256::from(u64::MAX) { u64::MAX } else { stack.to::<u64>() };
    let rewards = ((u(u128::from(inflator)) << 48usize) / u(Q48 + u128::from(c.seed_deflator))).as_limbs()[0];
    let seeds = to128((u(c.conc_liq) * U256::from(rewards)) >> 48usize)?;
    let add = if seeds == 0 { 0 } else { (U256::from(rewards) * u(seeds) / u(ck(seeds.checked_add(1))?)).as_limbs()[0] };
    c.conc_growth = ck(c.conc_growth.checked_add(add))?;
    c.ambient_seeds = ck(c.ambient_seeds.checked_add(seeds))?;
    Ok(())
}
