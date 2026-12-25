//! Файл: venues/bsc_dex/quote/cycle_opt.rs
//! Что делает: ОПТИМАЛЬНЫЙ вход цикла DEX ↔ DEX для сигнала (решение 124, дополнение координатора): вместо одного
//! фиксированного входа — вход с наибольшей прибылью на отрезке (0, cap]. Газ свопов и чаевые от входа не зависят (замер
//! газа пула — Usable.gas), поэтому максимум чистой прибыли = максимум валовой (выход − вход).
//! Решение 664: потолок бывает в миллион раз больше лучшего входа (займ). Прежний тернарный поиск сужал отрезок
//! по длине: за 30 шагов при 1 000 000 оставалась ячейка 5,2 USD, и любой вход меньше неё заменялся её серединой 2,6 —
//! круг с лучшим входом до нескольких долларов выглядел убыточным. Теперь:
//!
//! 1) сетка по степеням от потолка вниз, каждый вход втрое меньше (GRID точек — 8 порядков);
//! 2) уточнение вокруг лучшей точки между её соседями золотым сечением, один расчёт на шаг, до ширины TIGHT от входа.
//!    Лучшая — самая нижняя (убыточный круг: чем меньше вход, тем меньше убыток) — уточнять нечего.
//!
//! Расчётов — не больше 2 · size.refine_steps + 2, как было; обычно 20–40 вместо 62.
//! Вход, на котором шаг не исполним целиком, хуже любого исполнимого. Отказ посреди отрезка обычно не прячет точек по обе
//! стороны от него; узкий пик рядом с отказом между точками сетки пропустить можно (3 круга из 3000, до 0,04 USD).
//! size.refine_steps не задана — как раньше: сигнал на самом потолке (без подбора).
//! Исполнение подбирает вход заново в пределах бюджета ядра (core/cycle_plan.rs, поиск size_search.rs и cycle_near.rs).
//! Решение 668: shared — повороты и режимы одного круга в проходе вселенной ищут вход не с нуля.
//! Кто вызывает: quote/{cycle_scan, cycle_uni_calc}.rs.
//! От чего зависит: quote/{cycle, route_calc, path}.rs, ctx.rs.
//! Настройки: size.refine_steps (глобальная); потолок — через вызывающего.

use rust_decimal::Decimal;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::cycle;
use super::path::Path;
use super::route_calc::Leg;

/// Точек сетки по степеням: последняя — потолок / 3^17 (0,008 USD при 1 000 000).
const GRID: u64 = 18;
/// Во сколько раз соседние точки сетки отличаются.
const RATIO: Decimal = Decimal::from_parts(3, 0, 0, false, 0);
/// Меньшая часть золотого сечения.
const PART: Decimal = Decimal::from_parts(381_966, 0, 0, false, 6);
/// Уточнение останавливается, когда отрезок не шире этой доли входа.
const TIGHT: Decimal = Decimal::from_parts(1, 0, 0, false, 4);

/// Наименьшая полуширина отрезка у известной суммы (решение 668).
const WIDE: Decimal = Decimal::from_parts(1, 0, 0, false, 2);

/// Прибыль пути до газа (выход − вход). Ошибок нет.
fn gain(p: &Path) -> Decimal {
    p.usdt - p.coins
}

/// Лучший вход на (0, cap]. Принимает: ноги цикла, верхнюю границу входа (базовая). Возвращает: путь на лучшем входе
/// (coins — вход, usdt — выход). Ошибки: как cycle::eval на cap, если ни один вход не считается.
pub fn best(ctx: &Ctx, legs: &[Leg], cap: Decimal) -> GatewayResult<Path> {
    let Ok(steps) = ctx.global_int("size.refine_steps") else {
        return cycle::eval(ctx, legs, cap);
    };
    match pick(cap, steps, |x| cycle::eval(ctx, legs, x).ok(), gain) {
        Some(p) => Ok(p),
        None => cycle::eval(ctx, legs, cap),
    }
}

tokio::task_local! {
    /// Решение 668: лучшие входы поворотов одного круга, уже найденные в этом расчёте: (потолок, путь).
    static FOUND: std::cell::RefCell<Vec<(Decimal, Path)>>;
}

/// Расчёт одного круга: его повороты и режимы делят найденный вход (shared). Принимает: работу. Ошибок нет.
pub async fn circle<F: std::future::Future>(work: F) -> F::Output {
    FOUND.scope(Default::default(), work).await
}

/// Что делает: best с памятью круга (решение 668). Тот же поворот при потолке не выше и входе в его пределах — тот же
/// ответ. Другой поворот — поиск не с нуля: на лучшем потоке круга через его первый пул идёт известная сумма, свой лучший
/// вход отличается от неё не больше чем на долю прибыли. Отрезок — эта сумма ± две доли прибыли, до ширины 1 % (потеря —
/// квадрат ширины, меньше 0,0001 прибыли). Лучший вход у края отрезка, прежний упирался в потолок, пул в круге
/// повторяется или работа идёт не под circle — полный поиск. Принимает и ошибки: как best.
pub fn shared(ctx: &Ctx, legs: &[Leg], cap: Decimal) -> GatewayResult<Path> {
    let known = FOUND.try_with(|f| f.borrow().clone()).unwrap_or_default();
    let start = legs.first().map(|l| l.token_in);
    let head = |p: &Path| p.hops.first().map(|h| h.token_in);
    if let Some((_, p)) = known.iter().find(|(c, p)| head(p) == start && *c >= cap && p.coins <= cap) {
        return Ok(p.clone());
    }
    let once = !super::cycle_reuse::repeated(legs);
    let near = known.iter().filter(|(c, p)| once && p.coins < *c && gain(p) > Decimal::ZERO).find_map(|(_, p)| {
        let x = p.hops.iter().find(|h| Some(h.token_in) == start)?.pool_in;
        around(x, gain(p) / p.coins, cap, |x| cycle::eval(ctx, legs, x).ok(), gain)
    });
    let p = match near {
        Some(p) => p,
        None => best(ctx, legs, cap)?,
    };
    let _ = FOUND.try_with(|f| f.borrow_mut().push((cap, p.clone())));
    Ok(p)
}

/// Поиск у известной суммы `x` с долей прибыли `share` (см. shared). None — лучший вход может быть вне отрезка. Ошибок нет.
pub fn around<T>(
    x: Decimal,
    share: Decimal,
    cap: Decimal,
    mut eval: impl FnMut(Decimal) -> Option<T>,
    gain: impl Fn(&T) -> Decimal,
) -> Option<T> {
    let wide = (share * Decimal::TWO).max(WIDE);
    let (mut a, mut b) = (x * (Decimal::ONE - wide), x * (Decimal::ONE + wide));
    if share >= PART || b > cap {
        return None;
    }
    let (low, high) = (gain(&eval(a)?), gain(&eval(b)?));
    let (mut x, mut best) = (x, eval(x)?);
    if gain(&best) <= low.max(high) {
        return None;
    }
    while b - a > x * WIDE * Decimal::TWO {
        let up = b - x >= x - a;
        let y = if up { x + (b - x) * PART } else { x - (x - a) * PART };
        match eval(y).filter(|p| gain(p) > gain(&best)) {
            Some(p) if up => (a, x, best) = (x, y, p),
            Some(p) => (b, x, best) = (x, y, p),
            None if up => b = y,
            None => a = y,
        }
    }
    Some(best)
}

/// Что делает: сам поиск (см. шапку). Принимает: потолок, size.refine_steps, расчёт входа (None — не исполним) и прибыль
/// расчёта. Возвращает: лучший расчёт; None — ни один вход не посчитан. Ошибок нет.
pub fn pick<T>(cap: Decimal, steps: u64, mut eval: impl FnMut(Decimal) -> Option<T>, gain: impl Fn(&T) -> Decimal) -> Option<T> {
    let grid = GRID.min(steps.saturating_add(1));
    let mut left = steps.saturating_mul(2).saturating_add(2) - grid;
    let mut top: Option<(u64, Decimal, T)> = None;
    let mut x = cap;
    for i in 0..grid {
        if let Some(p) = eval(x)
            && top.as_ref().is_none_or(|t| gain(&p) >= gain(&t.2))
        {
            top = Some((i, x, p));
        }
        x /= RATIO;
    }
    let (i, mut x, mut best) = top?;
    if i + 1 == GRID {
        return Some(best);
    }
    let mut a = if i + 1 < grid { x / RATIO } else { Decimal::ZERO };
    let mut b = if i > 0 { (x * RATIO).min(cap) } else { cap };
    while left > 0 && b - a > x * TIGHT {
        left -= 1;
        // Новая точка — в большей из двух частей; лучше — отрезок сдвигается к ней, иначе она его конец.
        let up = b - x >= x - a;
        let y = if up { x + (b - x) * PART } else { x - (x - a) * PART };
        match eval(y).filter(|p| gain(p) > gain(&best)) {
            Some(p) => {
                if up {
                    a = x;
                } else {
                    b = x;
                }
                (x, best) = (y, p);
            }
            None if up => b = y,
            None => a = y,
        }
    }
    Some(best)
}
