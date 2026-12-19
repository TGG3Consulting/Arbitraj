//! Файл: venues/bsc_dex/math/llamma_swap.rs
//! Что делает: решение 581 (этап 2, LLAMMA) — get_dxdy контракта по полосам: _get_y0 (AMM.vy v1 :492-518),
//! get_dynamic_fee (:293-306), calc_swap_out (:855-1012) и обёртка _get_dxdy (:1015-1040). p_o — limit_p_o(price())
//! (math/llamma_v1.rs), комиссия полосы — max(get_dynamic_fee, max(fee, p_o[1])). admin_fee на выход не влияет.
//! Полоса вне прочитанного окна — None (формулы нет, сторона на лесенке). Выход — только при полном расходе входа:
//! «полосы кончились» (вход израсходован не весь) — get_dy None; get_dxdy отдаёт (потрачено, выход) как контракт.
//! Old (0.3.7 / 0.3.9): комиссия max(fee, p_o[1]) на весь обмен без комиссии полосы и без предела 10¹⁸ − 1,
//! в _get_y0 4·A, 2·A, A·p_o — checked, предел цены 10³⁶ / MAX_ORACLE_DN_POW — checked. V2 — как V1.
//! `unsafe_*` — wrapping, остальное checked → None (контракт откатился бы).
//! Кто вызывает: pools/llamma_formula.rs, quote/llamma_quote.rs; тесты (tests/qpause_581_llamma.rs).
//! От чего зависит: math/llamma_v1.rs, math/llamma_exp.rs, core/types/llamma.rs (Formula).
//! Настройки: нет.

use alloy_primitives::U256;

use crate::core::types::llamma::{Formula, Math};

use super::llamma_exp::p_oracle_up;
use super::llamma_v1::{MAX_TICKS, e18, limit_p_o, ud};

/// MAX_TICKS + MAX_SKIP_TICKS контракта.
const STEPS: usize = 50 + 1024;
/// MAX_TICKS_UINT.
const TICKS: usize = MAX_TICKS as usize;

/// Полоса [x, y] из окна. None — вне окна.
fn band(f: &Formula, n: i64) -> Option<[U256; 2]> {
    f.bands.get(usize::try_from(n.checked_sub(f.first_band)?).ok()?).copied()
}

/// _get_y0. None — откат.
fn y0(f: &Formula, x: U256, y: U256, po: U256, pu: U256) -> Option<U256> {
    let (a, am, e) = (f.a, f.a.wrapping_sub(U256::ONE), e18());
    if po.is_zero() {
        return None;
    }
    let mut b = U256::ZERO;
    if !x.is_zero() {
        b = ud(pu.checked_mul(am)?.checked_mul(x)?, po);
    }
    if !y.is_zero() {
        let t = a.checked_mul(po.checked_pow(U256::from(2u8))?)?.checked_div(pu)?.checked_mul(y)?;
        b = b.checked_add(ud(t, e))?;
    }
    let old = matches!(f.math, Math::Old { .. });
    // unsafe_mul у V1/V2, обычное (checked) умножение у Old.
    let m = |k: U256, v: U256| if old { k.checked_mul(v) } else { Some(k.wrapping_mul(v)) };
    if !x.is_zero() && !y.is_zero() {
        let four = m(U256::from(4u8), a)?.checked_mul(po)?.checked_mul(y)?;
        let d = b.checked_pow(U256::from(2u8))?.checked_add(ud(four, e).checked_mul(x)?)?;
        let top = b.checked_add(d.root(2))?.checked_mul(e)?;
        return Some(ud(top, m(m(U256::from(2u8), a)?, po)?));
    }
    Some(ud(b.checked_mul(e)?, m(a, po)?))
}

/// get_dynamic_fee. None — откат.
fn dynamic_fee(f: &Formula, po: U256, pu: U256) -> Option<U256> {
    let (a, am, quarter) = (f.a, f.a.wrapping_sub(U256::ONE), e18() / U256::from(4u8));
    let pcd = ud(ud(po.checked_pow(U256::from(2u8))?, pu).checked_mul(po)?, pu);
    let pcu = ud(ud(pcd.checked_mul(a)?, am).checked_mul(a)?, am);
    Some(if po < pcd {
        ud((pcd - po).checked_mul(quarter)?, pcd)
    } else if po > pcu {
        ud((po - pcu).checked_mul(quarter)?, po)
    } else {
        U256::ZERO
    })
}

/// Последняя полоса: выход полосы y − min(Inv / (f + x + x_dest) − g + 1, y). None — откат.
fn last(inv: U256, f: U256, x: U256, x_dest: U256, g: U256, y: U256) -> Option<U256> {
    let tick = inv.checked_div(f.checked_add(x.checked_add(x_dest)?)?)?.checked_sub(g)?.checked_add(U256::ONE)?;
    y.checked_sub(tick.min(y))
}

/// calc_swap_out(pump, in_amount, p_o): (in_amount, out_amount) после округления точностями. None — откат или окно.
fn swap_out(f: &Formula, pump: bool, input: U256, p_o: [U256; 2], prec: [U256; 2]) -> Option<(U256, U256)> {
    let (a, am, e) = (f.a, f.a.wrapping_sub(U256::ONE), e18());
    let old = matches!(f.math, Math::Old { .. });
    let [_, min_band, max_band] = f.bands_at;
    let mut n = f.bands_at[0];
    let mut pu = p_oracle_up(f, n)?;
    let [mut x, mut y] = band(f, n)?;
    let (mut left, fee, mut j) = (input, f.fee.max(p_o[1]), TICKS);
    let (mut used, mut out) = (U256::ZERO, U256::ZERO);
    for i in 0..STEPS {
        let (mut ff, mut g, mut inv, mut dyn_fee) = (U256::ZERO, U256::ZERO, U256::ZERO, fee);
        if !x.is_zero() || !y.is_zero() {
            if j == TICKS {
                j = 0;
            }
            let y_0 = y0(f, x, y, p_o[0], pu)?;
            ff = ud(a.checked_mul(y_0)?.checked_mul(p_o[0])?.checked_div(pu)?.checked_mul(p_o[0])?, e);
            g = ud(am.checked_mul(y_0)?.checked_mul(pu)?, p_o[0]);
            inv = ff.checked_add(x)?.checked_mul(g.checked_add(y)?)?;
            if !old {
                dyn_fee = dynamic_fee(f, p_o[0], pu)?.max(fee);
            }
        }
        let antifee = if old { ud(e * e, e.wrapping_sub(fee)) } else { ud(e * e, e.wrapping_sub(dyn_fee.min(e - U256::ONE))) };
        let ratio = ud(pu.checked_mul(e)?, p_o[0]);
        // pump: вход — занимаемая монета (x), выход — залог (y); dump — наоборот.
        let (have, give, k, h) = if pump { (y, x, g, ff) } else { (x, y, ff, g) };
        if !have.is_zero() && !k.is_zero() {
            let dest = ud(inv, k).checked_sub(h)?.checked_sub(give)?;
            let step = ud(dest.checked_mul(antifee)?, e);
            if step >= left {
                let dest = ud(left.checked_mul(e)?, antifee);
                let _x_after = give.checked_add(left)?;
                out = out.checked_add(last(inv, h, give, dest, k, have)?)?;
                used = input;
                break;
            }
            let step = step.max(U256::ONE);
            left = left.checked_sub(step)?;
            used = used.checked_add(step)?;
            out = out.checked_add(have)?;
        }
        if i != STEPS - 1 {
            let edge = if pump { n == max_band } else { n == min_band };
            if edge || j == TICKS - 1 {
                break;
            }
            let far = if !pump {
                ratio > f.max_oracle_dn_pow
            } else if old {
                ratio < (e * e).checked_div(f.max_oracle_dn_pow)?
            } else {
                ratio < ud(e * e, f.max_oracle_dn_pow)
            };
            if far {
                break;
            }
            if pump {
                n += 1;
                pu = ud(pu.checked_mul(am)?, a);
                [x, y] = [U256::ZERO, band(f, n)?[1]];
            } else {
                n -= 1;
                pu = ud(pu.checked_mul(a)?, am);
                [x, y] = [band(f, n)?[0], U256::ZERO];
            }
        }
        if j != TICKS {
            j += 1;
        }
    }
    let [pi, po] = prec;
    let used = ud(used.wrapping_add(pi.wrapping_sub(U256::ONE)), pi).wrapping_mul(pi);
    Some((used, ud(out, po).wrapping_mul(po)))
}

/// get_dy: выход get_dxdy, если вход расходуется полностью. side 0 — вход BORROWED (coins(0)).
/// None — откат, окно, неполный расход, side > 1.
pub fn get_dy(f: &Formula, side: usize, qty: U256) -> Option<U256> {
    let (used, out) = get_dxdy(f, side, qty)?;
    (used == qty).then_some(out)
}

/// get_dxdy(side, 1 − side, qty) контракта: (потрачено, выход). None — откат, окно, side > 1, qty 0.
pub fn get_dxdy(f: &Formula, side: usize, qty: U256) -> Option<(U256, U256)> {
    let [b, c] = f.precisions;
    let prec = match side {
        0 => [b, c],
        1 => [c, b],
        _ => return None,
    };
    if qty.is_zero() {
        return None;
    }
    let p_o = limit_p_o(f)?;
    let (used, out) = swap_out(f, side == 0, qty.checked_mul(prec[0])?, p_o, prec)?;
    Some((ud(used, prec[0]), ud(out, prec[1])))
}
