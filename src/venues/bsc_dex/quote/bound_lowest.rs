//! Файл: venues/bsc_dex/quote/bound_lowest.rs
//! Что делает: решение 602 — наименьшее значение выпуклой функции одной переменной по значению и производной (секущие с
//! концов отрезка): подбор цен токенов прямой стороны DEX (quote/bound_dual.rs). На строгость верха не влияет — только
//! на тесноту.
//! Кто вызывает: quote/bound_dual.rs.
//! От чего зависит: rust_decimal.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::bound_touch::{BIG, Res};

/// Ширина отрезка подбора (доля цены), при которой точнее уже незачем, и наименьший шаг секущей (доля отрезка).
const NARROW: Decimal = Decimal::from_parts(1, 0, 0, false, 9);
const STEP: Decimal = Decimal::from_parts(1, 0, 0, false, 1);

/// Наименьшая найденная точка выпуклой функции: аргумент, значение, данные точки.
pub(super) struct Low<T> {
    pub(super) at: Decimal,
    pub(super) value: Decimal,
    pub(super) data: T,
}

/// Что делает: наименьшее значение выпуклой функции на отрезке. Принимает: f(t) → (значение, производная, данные),
/// концы, нужное значение (не выше — стоп; доказанно выше — стоп), точность. Возвращает: лучшую посчитанную точку.
/// Ошибки: как у f. Конечность — отрезок каждый шаг короче хотя бы на STEP своей длины.
pub(super) fn lowest<T>(
    f: impl Fn(Decimal) -> Res<(Decimal, Decimal, T)>,
    (a, b): (Decimal, Decimal),
    want: Option<Decimal>,
    tol: Decimal,
) -> Res<Low<T>> {
    let zero = Decimal::ZERO;
    let (va, da, xa) = f(a)?;
    let (vb, db, xb) = f(b)?;
    let (mut l, mut r) = ((a, va, da), (b, vb, db));
    let mut best = if va <= vb {
        Low {
            at: a,
            value: va,
            data: xa,
        }
    } else {
        Low {
            at: b,
            value: vb,
            data: xb,
        }
    };
    while l.2 < zero && r.2 > zero && r.0 - l.0 > r.0 * NARROW {
        if want.is_some_and(|w| best.value <= w) {
            break;
        }
        // Пересечение касательных концов — нижняя оценка наименьшего.
        let width = r.0 - l.0;
        let dd = l.2.checked_sub(r.2).ok_or(BIG)?;
        let n =
            r.2.checked_mul(width)
                .and_then(|v| r.1.checked_sub(l.1)?.checked_sub(v));
        let t = n
            .and_then(|n| n.checked_div(dd))
            .ok_or(BIG)?
            .clamp(zero, width);
        let low =
            l.2.checked_mul(t)
                .and_then(|v| v.checked_add(l.1))
                .ok_or(BIG)?;
        if want.is_some_and(|w| low > w) || best.value - low <= tol {
            break;
        }
        let edge = width * STEP;
        let t = if t < edge || width - t < edge {
            width / Decimal::TWO
        } else {
            t
        };
        let m = l.0 + t;
        let (v, d, x) = f(m)?;
        if v < best.value {
            best = Low {
                at: m,
                value: v,
                data: x,
            };
        }
        if d > zero {
            r = (m, v, d)
        } else {
            l = (m, v, d)
        }
    }
    Ok(best)
}
