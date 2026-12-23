//! Файл: venues/bsc_dex/math/ledger.rs
//! Что делает: решение 580 — математика пары RouterLedger (SashimiSwap и класс): цена — формула V2 по учёту держателя
//! (getAmountOut / getAmountIn с комиссией DEX), выплата — не больше потолка хопа стороны выхода (касса держателя на
//! блоке снимка, core/types/pool_ledger.rs). Учёт не обрезается кассой (I2): касса — только порог.
//! Источник: UniswapV2Router02 SashimiSwap (Sourcify 1/0xe4fe6a45f354e845f954cddee6084603cedb9410):
//! `_swapSupportingFeeOnTransferTokens` (L769-L790) — вход = getTokenInPair − резерв, выход — UniswapV2Library.getAmountOut;
//! `_transferOut` (L443-L453) — учёт −= выход, перевод из кассы роутера (нехватка — хранилище, у которого 0: I3).
//! Кто вызывает: quote/pool_quote.rs, quote/pool_after.rs, quote/spot.rs, quote/depth_band.rs, quote/bound_rate.rs.
//! От чего зависит: math/v2.rs, math/full_math.rs, math/swap_cl.rs (Swapped).
//! Настройки: комиссию даёт вызывающий — dex.v2_fee_pct [DEX] (quote/pool_quote.rs v2_fee_pct).

use alloy_primitives::U256;

use crate::core::types::pool_ledger::LedgerState;

use super::full_math::mul_div;
use super::swap_cl::Swapped;
use super::v2;

/// Стороны (вход, выход) по направлению. Ошибок нет.
fn sides(zero_for_one: bool) -> (usize, usize) {
    if zero_for_one { (0, 1) } else { (1, 0) }
}

/// Обмен по учёту с потолком выплаты. Принимает: состояние, долю после комиссии (v2::fee_ratio), направление, точный
/// вход или выход, сумму. Возвращает: обмен; None — выход 0 (пара откатит INSUFFICIENT_OUTPUT_AMOUNT), выход больше
/// потолка хопа (касса держателя не заплатит — TRANSFER_FAILED) или расчёт невозможен.
pub fn swap(s: &LedgerState, fee: (U256, U256), zero_for_one: bool, exact_in: bool, amount: U256) -> Option<Swapped> {
    let (i, o) = sides(zero_for_one);
    let (r_in, r_out, cap) = (s.reserves[i], s.reserves[o], s.cap[o]);
    let (amount_in, amount_out) = if exact_in {
        (amount, v2::amount_out(amount, r_in, r_out, fee)?)
    } else {
        (v2::amount_in(amount, r_in, r_out, fee)?, amount)
    };
    (!amount_out.is_zero() && amount_out <= cap).then_some(Swapped { amount_in, amount_out, complete: true })
}

/// Обмен точного входа и состояние после него: учёт — по формуле (вход += сумма, выход −= выплата), потолок стороны
/// выхода −= выплата, касса снимка не меняется. Принимает: как swap. Возвращает: обмен и новое состояние; None — как swap.
pub fn after(s: &LedgerState, fee: (U256, U256), zero_for_one: bool, amount: U256) -> Option<(Swapped, LedgerState)> {
    let fill = swap(s, fee, zero_for_one, true, amount)?;
    let (i, o) = sides(zero_for_one);
    let mut next = s.clone();
    next.reserves[i] = s.reserves[i].checked_add(amount)?;
    next.reserves[o] = s.reserves[o].checked_sub(fill.amount_out)?;
    next.cap[o] = s.cap[o].checked_sub(fill.amount_out)?;
    Some((fill, next))
}

/// Монеты за `amount` встречного токена по цене учёта (проба продажи монеты: выход — встречный токен). None — касса
/// держателя по встречному токену пуста (продажа не заплатит), учёт пуст. Принимает: состояние, монета — token0 ли.
pub fn coins_for(s: &LedgerState, coin0: bool, amount: U256) -> Option<U256> {
    let (c, u) = sides(coin0);
    if s.cap[u].is_zero() || s.reserves[u].is_zero() {
        return None;
    }
    mul_div(amount, s.reserves[c], s.reserves[u])
}

/// Пуст ли пул: учёт содержит 0 или обе кассы держателя пусты (уровень пула; сторону решает spot/side_fit). Ошибок нет.
pub fn empty(s: &LedgerState) -> bool {
    s.reserves.contains(&U256::ZERO) || s.cap.iter().all(U256::is_zero)
}

/// Глубина полосы без комиссии (как depth_band xy_band): вход, сдвигающий цену учёта на полосу, но выход не больше
/// потолка хопа — иначе вход, дающий выход = потолку. Принимает: состояние, направление, долю полосы b (0..1), покупка
/// ли (покупка — отдано, продажа — получено), масштаб дроби. Возвращает: (сумма во встречном токене, полоса целиком).
pub fn band(s: &LedgerState, zero_for_one: bool, b: f64, buy: bool, scale: f64) -> Result<(U256, bool), String> {
    let (i, o) = sides(zero_for_one);
    let (r_in, r_out, cap) = (s.reserves[i], s.reserves[o], s.cap[o]);
    let grow = if buy { (1.0 + b).sqrt() - 1.0 } else { 1.0 / (1.0 - b).sqrt() - 1.0 };
    let none = (U256::ONE, U256::ONE);
    let eff = r_in.checked_mul(U256::from((grow * scale) as u128)).ok_or("RouterLedger: переполнение учёта")?
        / U256::from(scale as u128);
    let out = v2::amount_out(eff, r_in, r_out, none).unwrap_or(U256::ZERO);
    let (input, output, full) = if out <= cap {
        (eff, out, true)
    } else if cap.is_zero() {
        (U256::ZERO, U256::ZERO, false)
    } else {
        (v2::amount_in(cap, r_in, r_out, none).unwrap_or(U256::ZERO), cap, false)
    };
    if output.is_zero() {
        return Ok((U256::ZERO, full));
    }
    Ok((if buy { input } else { output }, full))
}

/// Строгий верх отдачи (как bound_rate V2): γ·учёт_выхода/учёт_входа — множители (учёт_выхода, γ_числ, учёт_входа,
/// γ_знам). None — касса стороны выхода пуста: выплаты нет, верх 0. Принимает: состояние, направление, долю после комиссии.
pub fn bound(s: &LedgerState, zero_for_one: bool, fee: (U256, U256)) -> Option<(U256, U256, U256, U256)> {
    let (i, o) = sides(zero_for_one);
    (!s.cap[o].is_zero()).then_some((s.reserves[o], fee.0, s.reserves[i], fee.1))
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloy_primitives::Address;

    fn st(cash: [u64; 2]) -> LedgerState {
        let c = [U256::from(cash[0]), U256::from(cash[1])];
        LedgerState::read([U256::from(1_000_000u64), U256::from(2_000_000u64)], c, 1, Address::ZERO)
    }

    #[test]
    fn payout_above_cash_is_refused_and_after_lowers_cap_only() {
        let fee = (U256::from(997u32), U256::from(1000u32));
        let s = st([0, 100]);
        assert_eq!(swap(&s, fee, true, true, U256::from(50u8)).unwrap().amount_out, U256::from(99u8));
        assert!(swap(&s, fee, true, true, U256::from(60u8)).is_none());
        assert!(swap(&s, fee, false, true, U256::from(60u8)).is_none());
        let (_, n) = after(&s, fee, true, U256::from(50u8)).unwrap();
        assert_eq!((n.cap[1], n.cash[1]), (U256::ONE, U256::from(100u8)));
        assert!(empty(&st([0, 0])) && !empty(&s));
        assert!(coins_for(&s, false, U256::from(10u8)).is_none());
    }
}
