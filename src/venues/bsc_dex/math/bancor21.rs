//! Файл: venues/bsc_dex/math/bancor21.rs
//! Что делает: решение 581 (А) — точная формула обмена Bancor 2.1 по хранимым балансам конвертера и доказательство
//! её на блоке по точкам лесенки rateByPath того же блока.
//! Источник: bancorprotocol/contracts-solidity master 78c5736da (= v0.7.15), теги v0.6.25 … v0.7.0. Сеть: rateByPath —
//! шаги [s, anchor, t] через getReturn(owner(anchor)) (BancorNetwork.sol:100-116; откат шага → 0, :379-399). Шаг (тип 3
//! StandardPoolConverter.sol:568-598, тип 1 LiquidityPoolV1Converter.sol:90-109 при равных весах — BancorFormula.sol
//! :427-428): T = ⌊B_t·x / (B_s + x)⌋ (:1115-1123, SafeMath — переполнение = откат), F = ⌊T·f / 10⁶⌋ (:479-481,
//! ConverterBase.sol:461-463), выход T − F (:597); B — хранимые балансы (getConnectorBalance, :1281-1283), f —
//! conversionFee() в миллионных долях (PPM_RESOLUTION = 10⁶ — константа контракта). Мост — два шага подряд.
//! Доказательство (proven): формула совпала до wei со ВСЕМИ точками стороны и годных точек (выход ≥ наименьшего
//! выхода решения 393, ⌈100 / dex.quoter_max_diff_pct⌉ единиц) не меньше двух. Иначе сторона остаётся на хорде лесенки
//! (тип 2, тип 1 с неравными весами, тип 4, версии < 28 с комиссией, торговля выключена, развёрнутый код ≠ исходник).
//! Область: только x ≤ входа последней точки стороны (как лесенка, quote/pmm_ladder.rs wallet_amounts) — глубина и
//! спот по лесенке не меняются.
//! Кто вызывает: quote/bancor21_quote.rs, pools/bancor_legacy_quotes.rs (proven).
//! От чего зависит: core/types/bancor_legacy.rs, core/types/LadderPoint.
//! Настройки: нет (порог годной точки даёт вызывающий — dex.quoter_max_diff_pct, quote/side_fit.rs min_units).

use alloy_primitives::U256;

use crate::core::types::LadderPoint;
use crate::core::types::bancor_legacy::BancorLegacyState;

/// Знаменатель комиссии конвертера (PPM_RESOLUTION контракта, ConverterBase.sol).
const PPM: u32 = 1_000_000;

/// Один шаг сети: баланс входа, баланс выхода (хранимые), комиссия конвертера, ppm.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hop {
    pub source: U256,
    pub target: U256,
    pub fee_ppm: u32,
}

/// Выход одного шага (см. шапку). None — нулевой баланс входа или выхода (require(B_s > 0 && B_t > 0) контракта,
/// StandardPoolConverter.sol:1121 — у сети откат → 0), переполнение или комиссия больше 10⁶. Ошибок нет.
pub fn hop(h: &Hop, x: U256) -> Option<U256> {
    if h.fee_ppm > PPM || h.source.is_zero() || h.target.is_zero() {
        return None;
    }
    let den = h.source.checked_add(x)?;
    if den.is_zero() {
        return None;
    }
    let t = h.target.checked_mul(x)? / den;
    let f = t.checked_mul(U256::from(h.fee_ppm))? / U256::from(PPM);
    t.checked_sub(f)
}

/// Выход пути: шаги по порядку. None — любой шаг не посчитан. Ошибок нет.
pub fn out(hops: &[Hop], x: U256) -> Option<U256> {
    hops.iter().try_fold(x, |v, h| hop(h, v))
}

/// Шаги стороны входа `side` (0 / 1 — tokens[side]) по состоянию конвертера: одиночный — один шаг; мост — шаг A
/// (balances[вход], mid[0], fee_ppm) и шаг B (mid[1], balances[выход], bridge.fee_ppm), обратное — зеркально.
/// None — side не 0/1. Ошибок нет.
pub fn hops(s: &BancorLegacyState, side: usize) -> Option<Vec<Hop>> {
    let (i, o) = match side {
        0 => (0, 1),
        1 => (1, 0),
        _ => return None,
    };
    let Some(b) = &s.second else {
        return Some(vec![Hop {
            source: s.balances[i],
            target: s.balances[o],
            fee_ppm: s.fee_ppm,
        }]);
    };
    let a = |source, target| Hop { source, target, fee_ppm: s.fee_ppm };
    let z = |source, target| Hop { source, target, fee_ppm: b.fee_ppm };
    Some(if side == 0 {
        vec![a(s.balances[0], b.mid_balances[0]), z(b.mid_balances[1], s.balances[1])]
    } else {
        vec![z(s.balances[1], b.mid_balances[1]), a(b.mid_balances[0], s.balances[0])]
    })
}

/// Доказательство формулы на точках стороны (см. шапку). Принимает: шаги, точки стороны, наименьший выход годной
/// точки. Возвращает: true — все точки совпали до wei и годных ≥ 2. Ошибок нет.
pub fn proven(hops: &[Hop], points: &[LadderPoint], min_out: U256) -> bool {
    let all = points
        .iter()
        .all(|p| out(hops, p.amount_in) == Some(p.amount_out));
    let good = points.iter().filter(|p| p.amount_out >= min_out).count();
    all && good >= 2
}

/// Обратная задача: наименьший x ∈ [1, last] с out(x) ≥ y (выход монотонно не убывает по x — двоичный поиск).
/// None — y = 0, out(last) < y или не посчитан. Ошибок нет.
pub fn input_for(hops: &[Hop], last: U256, y: U256) -> Option<U256> {
    if y.is_zero() || last.is_zero() || out(hops, last)? < y {
        return None;
    }
    let (mut lo, mut hi) = (U256::ONE, last);
    while lo < hi {
        let mid = lo + (hi - lo) / U256::from(2u8);
        if out(hops, mid).is_some_and(|v| v >= y) {
            hi = mid;
        } else {
            lo = mid + U256::ONE;
        }
    }
    Some(lo)
}
