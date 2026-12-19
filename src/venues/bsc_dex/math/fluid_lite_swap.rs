//! Файл: venues/bsc_dex/math/fluid_lite_swap.rs
//! Что делает: решение 581 (этап 2, Fluid DEX Lite) — выход точного входа: порт `_swapIn` (core/coreInternals.sol:7-147,
//! fluid-contracts-public@404d73f, сборка развёрнутого ядра 0xBbcb…6e00). Цена центра и мнимые резервы —
//! math/fluid_lite_prices.rs. Шаги:
//! - вход → 9 знаков (TOKENS_DECIMALS_PRECISION): знаков больше 9 — деление вниз, иначе умножение (:25-31, :55-59);
//! - откаты: вход < 10⁴ или > X60 (:33-35), вход > мнимого резерва входа / 2 (:36-38);
//! - fee = in·f // 10⁶ (:40); out = (in − fee)·Y // (X + in − fee) (:42); запас входа += in − fee·revenueCut // 100 (:43);
//! - запас выхода < out — откат (:45-47); соотношение запасов к цене центра — откат (:50-52, :77-79);
//! - запас > X60 — откат (:103-105); выход из 9 знаков: знаков больше 9 — умножение (checked), иначе деление вниз
//!   (:123-127, :139-143).
//!
//! Блок `unchecked` (:24-80) — wrapping U256; деление на 0 — откат (None). Ребаланс (:82-98) пишет только время.
//! Кто вызывает: pools/fluid_lite_proof.rs, quote/fluid_lite_formula.rs.
//! От чего зависит: math/fluid_lite_prices.rs, core/types/fluid_dex_lite.rs (Slots).
//! Настройки: нет.

use alloy_primitives::U256;

use crate::core::types::fluid_dex_lite::Slots;

use super::fluid_lite_prices::{bits, prices, ten};

/// Битовые сдвиги _dexVariables (libraries/dexLiteSlotsLink.sol): знаки token0 / token1.
const DEC: [usize; 2] = [126, 131];

/// 10^(знаки − 9) или 10^(9 − знаки): (больше ли 9, степень). None — знаков больше 18 (InvalidPower).
fn scale(dec: U256) -> Option<(bool, U256)> {
    let d = dec.to::<u32>();
    let p = if d > 9 { d - 9 } else { 9 - d };
    (p <= 9).then(|| (d > 9, ten(p)))
}

/// Выход точного входа (см. шапку). Принимает: слоты пары, вход token0 (true) или token1, сумму в единицах токена.
/// Возвращает: выход в единицах токена выхода; None — контракт откатился бы. Ошибок нет.
pub fn swap_in(s: &Slots, zero_for_one: bool, amount: U256) -> Option<U256> {
    let dv = s.dex_variables;
    let (center, i0, i1) = prices(s)?;
    let (a, b) = if zero_for_one { (0, 1) } else { (1, 0) };
    let (div_in, p_in) = scale(bits(dv, DEC[a], 5))?;
    let x = if div_in { amount / p_in } else { amount.wrapping_mul(p_in) };
    let x60 = (U256::ONE << 60) - U256::ONE;
    let (ri, ro) = if zero_for_one { (i0, i1) } else { (i1, i0) };
    if x < ten(4) || x > x60 || x > ri / U256::from(2u8) {
        return None;
    }
    let fee = x.wrapping_mul(bits(dv, 0, 13)) / ten(6);
    let net = x.wrapping_sub(fee);
    let out = net.wrapping_mul(ro).checked_div(ri.wrapping_add(net))?;
    let (mut s0, mut s1) = (bits(dv, 136, 60), bits(dv, 196, 60));
    let cut = fee.wrapping_mul(bits(dv, 13, 7)) / ten(2);
    let (sin, sout) = if zero_for_one { (&mut s0, &mut s1) } else { (&mut s1, &mut s0) };
    *sin = sin.wrapping_add(x.wrapping_sub(cut));
    if *sout < out {
        return None;
    }
    *sout -= out;
    let floor = ten(27).wrapping_mul(ten(4));
    let bad = if zero_for_one {
        s1 < s0.wrapping_mul(center) / floor
    } else {
        s0 < s1.wrapping_mul(ten(27)).checked_div(center.wrapping_mul(ten(4)))?
    };
    if bad || s0 > x60 || s1 > x60 {
        return None;
    }
    let (mul_out, p_out) = scale(bits(dv, DEC[b], 5))?;
    if mul_out { out.checked_mul(p_out) } else { Some(out / p_out) }
}
