//! Файл: venues/bsc_dex/math/ladder_proof.rs
//! Что делает: решение 581 (этап 2) — общее доказательство формулы лесенного вида на блоке и обратная задача:
//! - proven: формула совпала до wei со ВСЕМИ точками стороны этого чтения и годных точек (выход ≥ наименьшего выхода
//!   решения 393, ⌈100 / dex.quoter_max_diff_pct⌉ единиц) не меньше двух — иначе сторона на хорде лесенки;
//! - input_for: наименьший вход x ∈ [1, вход последней точки] с выходом ≥ y (выход по x не убывает — двоичный поиск).
//!
//! Формула вида передаётся функцией «вход → выход» (None — контракт откатился бы). Bancor 2.1 — math/bancor21.rs.
//! Кто вызывает: pools/yield_basis_virtual.rs, quote/yb_virtual_quote.rs; тесты (tests/qpause_581_chord.rs).
//! От чего зависит: core/types (LadderPoint).
//! Настройки: нет (порог даёт вызывающий).

use alloy_primitives::U256;

use crate::core::types::LadderPoint;

/// Доказательство на точках стороны (см. шапку). Ошибок нет.
pub fn proven(points: &[LadderPoint], min_out: U256, f: impl Fn(U256) -> Option<U256>) -> bool {
    let all = points.iter().all(|p| f(p.amount_in) == Some(p.amount_out));
    all && points.iter().filter(|p| p.amount_out >= min_out).count() >= 2
}

/// Обратная задача (см. шапку). None — y = 0, last = 0, выход на last меньше y или не посчитан. Ошибок нет.
pub fn input_for(last: U256, y: U256, f: impl Fn(U256) -> Option<U256>) -> Option<U256> {
    if y.is_zero() || last.is_zero() || f(last)? < y {
        return None;
    }
    let (mut lo, mut hi) = (U256::ONE, last);
    while lo < hi {
        let mid = lo + (hi - lo) / U256::from(2u8);
        if f(mid).is_some_and(|v| v >= y) {
            hi = mid;
        } else {
            lo = mid + U256::ONE;
        }
    }
    Some(lo)
}

/// Котировка доказанной стороны: точный вход — только x ≤ входа последней точки; точный выход — наименьший вход.
/// Возвращает: (вход, выход); None — сумма 0, вне области, выход 0. Ошибок нет.
pub fn swapped(
    points: &[LadderPoint],
    exact_in: bool,
    amount: U256,
    f: impl Fn(U256) -> Option<U256>,
) -> Option<(U256, U256)> {
    let last = points.last()?.amount_in;
    if amount.is_zero() {
        return None;
    }
    let x = if exact_in { (amount <= last).then_some(amount)? } else { input_for(last, amount, &f)? };
    let y = f(x)?;
    (!y.is_zero()).then_some((x, y))
}
