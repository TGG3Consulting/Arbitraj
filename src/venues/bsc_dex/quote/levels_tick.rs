//! Файл: venues/bsc_dex/quote/levels_tick.rs
//! Что делает: решение 585 ч. 4 (группа 1) — порт цены тика Mangrove v2 для частичного исполнения оффера: построчно
//! mangrovedao/mangrove-core v2.0.1 (развёрнут на Arbitrum: @mangrovedao/mangrove-deployments 2.2.4-6, Mangrove 2.0.1)
//! lib/core/TickLib.sol — nonNormalizedRatioFromTick, ratioFromTick, divExpUp, inboundFromOutboundUp,
//! outboundFromInbound; константы — lib/core/Constants.sol (LOG_BP_SHIFT = 235, LOG_BP_2X235, MAX_TICK = 887272).
//! Числа ниже — константы протокола из исходника (не настройки бота).
//! Кто вызывает: quote/levels_pricing.rs (Rule::Mangrove).
use alloy_primitives::U256;

/// Множители 1.0001^(−2^i) << 128 и добавочный сдвиг (TickLib.sol nonNormalizedRatioFromTick).
const STEPS: [(u32, &str, i64); 19] = [
    (0x2, "fff2e50f5f656932ef12357cf3c7fdcb", 0), (0x4, "ffe5caca7e10e4e61c3624eaa0941ccf", 0),
    (0x8, "ffcb9843d60f6159c9db58835c926643", 0), (0x10, "ff973b41fa98c081472e6896dfb254bf", 0),
    (0x20, "ff2ea16466c96a3843ec78b326b52860", 0), (0x40, "fe5dee046a99a2a811c461f1969c3052", 0),
    (0x80, "fcbe86c7900a88aedcffc83b479aa3a3", 0), (0x100, "f987a7253ac413176f2b074cf7815e53", 0),
    (0x200, "f3392b0822b70005940c7a398e4b70f2", 0), (0x400, "e7159475a2c29b7443b29c7fa6e889d8", 0),
    (0x800, "d097f3bdfd2022b8845ad8f792aa5825", 0), (0x1000, "a9f746462d870fdf8a65dc1f90e061e4", 0),
    (0x2000, "e1b0d342ada5437121767bec575e65ed", 1), (0x4000, "c6f84d7e5f423f66048c541550bf3e96", 2),
    (0x8000, "9aa508b5b7a84e1c677de54f3e99bc8f", 4), (0x10000, "bad5f1bdb70232cd33865244bdcc089c", 9),
    (0x20000, "885b9613d7e87aa498106fb7fa5edd37", 18), (0x40000, "9142e0723efb884889d1f447715afacd", 37),
    (0x80000, "a4d9a773d61316918f140bd96e8e6814", 75),
];
const FIRST: &str = "fff97272373d413259a46990580e2139";
const LOG_BP_2X235: &str = "382733217082594961806491056566382061424140926068392360945012727618364717537";
const MAX_TICK: i64 = 887272;

fn hex(s: &str) -> U256 {
    U256::from_str_radix(s, 16).unwrap_or_default()
}

/// 1.0001^tick как (мантисса, показатель со знаком) без нормализации. None — |tick| вне MAX_TICK.
fn non_normalized(tick: i32) -> Option<(U256, i64)> {
    let abs = i64::from(tick).unsigned_abs();
    if abs > MAX_TICK as u64 {
        return None;
    }
    let mut man = if abs & 1 != 0 { hex(FIRST) } else { U256::from(1u8) << 128usize };
    let mut extra = 0i64;
    for (bit, c, shift) in STEPS {
        if abs & u64::from(bit) != 0 {
            man = man.checked_mul(hex(c))? >> 128usize;
            extra += shift;
        }
    }
    if tick > 0 {
        // Solidity: man := add(div(sub(0, man), man), 1) — деление 2^256 на мантиссу.
        man = U256::ZERO.wrapping_sub(man) / man + U256::from(1u8);
        extra = -extra;
    }
    Some((man, 128 + extra))
}

/// ratioFromTick: нормализованная мантисса (128 бит) и показатель (≥ 0). None — тик вне диапазона.
pub fn ratio(tick: i32) -> Option<(U256, u32)> {
    let (mut man, exp) = non_normalized(tick)?;
    let l = U256::from_str_radix(LOG_BP_2X235, 10).ok()?;
    let mag: U256 = U256::from(i64::from(tick).unsigned_abs()) << 235usize;
    // floor(tick·2^235 / LOG_BP_2X235) к минус бесконечности (sdiv + поправка на отрицательный остаток).
    let q = i64::try_from(mag / l).ok()?;
    let log2 = if tick >= 0 { q } else if (mag % l).is_zero() { -q } else { -q - 1 };
    let diff = log2 + exp - 127;
    man = if diff > 0 { man >> (diff as usize) } else { man << ((-diff) as usize) };
    u32::try_from(127 - log2).ok().map(|e| (man, e))
}

/// a / 2^e с округлением вверх (TickLib.sol divExpUp).
fn div_exp_up(a: U256, e: u32) -> U256 {
    if e >= 256 {
        return U256::from(u8::from(!a.is_zero()));
    }
    let mask = (U256::from(1u8) << e as usize) - U256::from(1u8);
    (a >> e as usize) + U256::from(u8::from(!(a & mask).is_zero()))
}

/// inboundFromOutboundUp(tick, out): сколько входа берёт оффер за `out` выхода (вверх). None — тик вне диапазона.
pub fn inbound_up(tick: i32, out: U256) -> Option<U256> {
    let (sig, exp) = ratio(tick)?;
    Some(div_exp_up(sig.checked_mul(out)?, exp))
}

/// outboundFromInbound(tick, inp): сколько выхода даёт оффер за `inp` входа (вниз). None — тик вне диапазона.
pub fn outbound(tick: i32, inp: U256) -> Option<U256> {
    let (sig, exp) = ratio(tick.checked_neg()?)?;
    let p = sig.checked_mul(inp)?;
    Some(if exp >= 256 { U256::ZERO } else { p >> exp as usize })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tick_zero_is_one() {
        // TickLib: тик 0 — цена 1 (мантисса 2^127, показатель 127).
        assert_eq!(ratio(0), Some((U256::from(1u8) << 127usize, 127u32)));
        let x = U256::from(123_456_789u64);
        assert_eq!(inbound_up(0, x), Some(x));
        assert_eq!(outbound(0, x), Some(x));
        assert_eq!(ratio(887273), None);
    }

    #[test]
    fn positive_tick_costs_more_than_negative() {
        let x = U256::from(10u64).pow(U256::from(18u8));
        let up = inbound_up(100, x).unwrap();
        let down = inbound_up(-100, x).unwrap();
        assert!(up > x && down < x);
        assert!(outbound(100, up).unwrap() <= x);
    }
}
