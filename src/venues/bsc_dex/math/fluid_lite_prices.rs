//! Файл: venues/bsc_dex/math/fluid_lite_prices.rs
//! Что делает: решение 581 (этап 2, Fluid DEX Lite) — цена центра и мнимые резервы пары на блоке: порт
//! `_getPricesAndReserves` (core/helpers.sol:270-~400) с `_calcCenterPrice` (:216-268), `_calcRangeShifting` (:143-172),
//! `_calcShiftingDone`, `_calculateReservesOutsideRange` (:81-…), ребалансом центра по времени, пределами min/max центра,
//! геометрическим средним (solmate sqrt — вниз). Источник: Instadapp/fluid-contracts-public@404d73f, сборка развёрнутого
//! ядра 0xBbcb…6e00 (deployments/mainnet/solcInputs/050ab2b8….json); раскладка битов — libraries/dexLiteSlotsLink.sol,
//! константы — other/constantVariables.sol (константы протокола, не настройки).
//! Блоки `unchecked` — wrapping U256; деление на 0 — откат (None). Запись в хранилище (конец сдвигов) на выход не влияет.
//! Кто вызывает: math/fluid_lite_swap.rs.
//! От чего зависит: core/types/fluid_dex_lite.rs (Slots).
//! Настройки: нет.

use alloy_primitives::U256;

use crate::core::types::fluid_dex_lite::Slots;

/// Поле битов: (значение >> сдвиг) & (2^ширина − 1).
pub(super) fn bits(v: U256, shift: usize, width: usize) -> U256 {
    (v >> shift) & ((U256::ONE << width) - U256::ONE)
}

/// 10^n.
pub(super) fn ten(n: u32) -> U256 {
    U256::from(10u8).pow(U256::from(n))
}

/// Сжатое число «коэффициент, порядок»: (x >> 8) << (x & 0xFF) (DEFAULT_EXPONENT_SIZE / MASK). None — сдвиг ≥ 256.
fn expand(x: U256) -> Option<U256> {
    let e = (x & U256::from(0xffu8)).to::<usize>();
    (e < 256).then(|| (x >> 8) << e)
}

/// a·b / c в unchecked: умножение по модулю 2²⁵⁶, деление на 0 — None.
fn wmd(a: U256, b: U256, c: U256) -> Option<U256> {
    a.wrapping_mul(b).checked_div(c)
}

/// _calcShiftingDone (unchecked). None — длительность 0.
fn shifting(cur: U256, old: U256, passed: U256, dur: U256) -> Option<U256> {
    Some(if cur > old {
        old.wrapping_add(wmd(cur.wrapping_sub(old), passed, dur)?)
    } else {
        old.wrapping_sub(wmd(old.wrapping_sub(cur), passed, dur)?)
    })
}

/// Цена центра (активный сдвиг — _calcCenterPrice). None — нужна внешняя цена, а её нет; деление на 0.
fn center(s: &Slots, t: U256) -> Option<U256> {
    let dv = s.dex_variables;
    if bits(dv, 22, 1).is_zero() {
        if bits(dv, 63, 19).is_zero() {
            return expand(bits(dv, 23, 40));
        }
        return s.external_center;
    }
    let cs = s.center_shift;
    let mut old = expand(bits(dv, 23, 40))?;
    let from = bits(cs, 0, 33).max(bits(cs, 153, 33));
    let mut new = s.external_center?;
    let shift = wmd(old.wrapping_mul(bits(cs, 113, 20)), t.wrapping_sub(from), bits(cs, 133, 20).wrapping_mul(ten(6)))?;
    if new > old {
        old = old.wrapping_add(shift);
        if new > old {
            new = old;
        }
    } else {
        old = if old > shift { old - shift } else { U256::ZERO };
        if new < old {
            new = old;
        }
    }
    Some(new)
}

/// Цены границ диапазона от центра (unchecked): верх = c·10⁴ / (10⁴ − верх%), низ = c·(10⁴ − низ%) / 10⁴.
fn range(c: U256, up: U256, low: U256) -> Option<(U256, U256)> {
    let four = ten(4);
    Some((wmd(c, four, four.wrapping_sub(up))?, wmd(c, four.wrapping_sub(low), four)?))
}

/// _calculateReservesOutsideRange (unchecked). None — деление на 0.
fn outside(gp: U256, pa: U256, rx: U256, ry: U256) -> Option<(U256, U256)> {
    let pp = ten(27);
    let p1 = pa.wrapping_sub(gp);
    let p2 = gp.wrapping_mul(rx).wrapping_add(ry.wrapping_mul(pp)).checked_div(U256::from(2u8).wrapping_mul(p1))?;
    let inner = wmd(rx.wrapping_mul(ry), pp, p1)?.wrapping_add(p2.wrapping_mul(p2));
    let xa = p2.wrapping_add(inner.root(2));
    Some((xa, xa.wrapping_mul(gp) / pp))
}

/// (цена центра, мнимый резерв token0, мнимый резерв token1) на блоке (см. шапку). None — откат или нет внешней цены.
pub fn prices(s: &Slots) -> Option<(U256, U256, U256)> {
    let dv = s.dex_variables;
    let t = U256::from(s.timestamp);
    let (s0, s1) = (bits(dv, 136, 60), bits(dv, 196, 60));
    let mut c = center(s, t)?;
    let (mut up, mut low) = (bits(dv, 83, 14), bits(dv, 97, 14));
    if bits(dv, 82, 1) == U256::ONE {
        let rs = s.range_shift;
        let (dur, start) = (bits(rs, 28, 20), bits(rs, 48, 33));
        if start.wrapping_add(dur) >= t {
            let passed = t.wrapping_sub(start);
            (up, low) = (shifting(up, bits(rs, 0, 14), passed, dur)?, shifting(low, bits(rs, 14, 14), passed, dur)?);
        }
    }
    let (mut upper, mut lower) = range(c, up, low)?;
    let status = bits(dv, 20, 2);
    if status > U256::ONE {
        let cs = s.center_shift;
        let time = bits(cs, 33, 24);
        let elapsed = t.wrapping_sub(bits(cs, 0, 33));
        c = match (status == U256::from(2u8), elapsed < time) {
            (true, true) => c.wrapping_add(wmd(upper.wrapping_sub(c), elapsed, time)?),
            (true, false) => upper,
            (false, true) => c.wrapping_sub(wmd(c.wrapping_sub(lower), elapsed, time)?),
            (false, false) => lower,
        };
        if !cs.is_zero() {
            let max = expand(bits(cs, 57, 28))?;
            let min = expand(bits(cs, 85, 28))?;
            c = if c > max { max } else { c.max(min) };
            (upper, lower) = range(c, up, low)?;
        }
    }
    let e18 = ten(18);
    let gm = if upper < ten(38) {
        upper.wrapping_mul(lower).root(2)
    } else {
        (upper / e18).wrapping_mul(lower / e18).root(2).wrapping_mul(e18)
    };
    let (x0, x1) = if gm < ten(27) {
        outside(gm, upper, s0, s1)?
    } else {
        let inv = ten(54);
        let (b, a) = outside(inv.checked_div(gm)?, inv.checked_div(lower)?, s1, s0)?;
        (a, b)
    };
    Some((c, x0.wrapping_add(s0), x1.wrapping_add(s1)))
}
