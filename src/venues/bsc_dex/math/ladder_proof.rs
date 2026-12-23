//! Файл: venues/bsc_dex/math/ladder_proof.rs
//! Что делает: решение 581 (этап 2) — общее доказательство формулы лесенного вида на блоке и обратная задача:
//! - proven: формула совпала до wei со ВСЕМИ точками стороны этого чтения и годных точек (выход ≥ наименьшего выхода
//!   решения 393, ⌈100 / dex.quoter_max_diff_pct⌉ единиц) не меньше двух — иначе сторона на хорде лесенки;
//! - prefix: то же по чтениям перед сделкой, где слова могло не хватить, — формула кончается перед такой точкой;
//! - input_for: наименьший вход x ∈ [1, last] с выходом ≥ y при неубывающем выходе — двоичный поиск; выход местами падает —
//!   вход с выходом ≥ y, у которого на единицу меньше выход < y.
//!
//! Формула вида передаётся функцией «вход → выход» (None — контракт откатился бы). Bancor 2.1 — math/bancor21.rs.
//! Кто вызывает: pools/ и quote/ видов с формулой (YieldBasis, Fluid Lite, LLAMMA, Ambient); тесты (tests/qpause_581_*.rs).
//! От чего зависит: core/types (LadderPoint).
//! Настройки: нет (порог даёт вызывающий).

use alloy_primitives::U256;

use crate::core::types::LadderPoint;

/// Доказательство на точках стороны (см. шапку). Ошибок нет.
pub fn proven(points: &[LadderPoint], min_out: U256, f: impl Fn(U256) -> Option<U256>) -> bool {
    let all = points.iter().all(|p| f(p.amount_in) == Some(p.amount_out));
    all && points.iter().filter(|p| p.amount_out >= min_out).count() >= 2
}

/// Ответ формулы по неполным чтениям (решение 581, Б1): выход, не хватило прочитанного, контракт откатился бы.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Got {
    Out(U256),
    Missing,
    Revert,
}

/// Доказательство по неполным чтениям: сколько первых точек (вход по возрастанию) совпало до wei до первой, на которую
/// не хватило прочитанного. 0 — расхождение или откат до неё либо годных точек меньше двух. Ошибок нет.
pub fn prefix(points: &[LadderPoint], min_out: U256, f: impl Fn(U256) -> Got) -> usize {
    let mut n = 0;
    for p in points {
        match f(p.amount_in) {
            Got::Out(v) if v == p.amount_out => n += 1,
            Got::Missing => break,
            _ => return 0,
        }
    }
    if points[..n].iter().filter(|p| p.amount_out >= min_out).count() < 2 { 0 } else { n }
}

/// Разошлась ли формула по неполным чтениям с точками до первой, на которую не хватило прочитанного: true — потеря
/// стороны не от нехватки. Ошибок нет.
pub fn differs(points: &[LadderPoint], f: impl Fn(U256) -> Got) -> bool {
    let first = points.iter().map(|p| (p.amount_out, f(p.amount_in))).find(|(out, g)| *g != Got::Out(*out));
    first.is_some_and(|(_, g)| g != Got::Missing)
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
    if amount.is_zero() {
        return None;
    }
    let x = if exact_in {
        (amount <= points.last()?.amount_in).then_some(amount)?
    } else {
        // Поиск — до первой точки с выходом ≥ amount: выход с комиссией от суммы (YieldBasis v3.0.0) может местами падать.
        let to = points.iter().filter(|p| p.amount_out >= amount).min_by_key(|p| p.amount_in)?;
        input_for(to.amount_in, amount, &f)?
    };
    let y = f(x)?;
    (!y.is_zero()).then_some((x, y))
}
