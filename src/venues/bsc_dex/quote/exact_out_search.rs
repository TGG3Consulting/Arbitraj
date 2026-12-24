//! Файл: venues/bsc_dex/quote/exact_out_search.rs
//! Что делает: решения 509 (п. 3), 620 (К9) — подбор наименьшего входа под нужный выход по одной прямой формуле пула
//! (чистая функция, без сети и настроек). Вынесено из exact_out_fit.rs.
//! Кто вызывает: quote/exact_out_fit.rs (swap_out), тесты.
//! От чего зависит: quote/exact_out_start.rs (точка старта). Настройки: нет (предел расчётов — параметром).

use alloy_primitives::U256;

use super::exact_out_start;

/// Подбор наименьшего входа x с payout(x) ≥ want (payout — прямая формула; None — обмен невозможен).
/// Фаза 1 — секущая по двум последним точкам (старт: want и пропорция) до окрестности ответа; фаза 2 — «галоп» шагами
/// 1, 2, 4, … (в долях 1/1024 цены единицы выхода) от найденной точки до скобки [мало, достаточно] и деление пополам до
/// такой же точности. Все вызовы payout — в пределе `iters`; предел кончился — наименьший найденный достаточный вход.
/// Принимает: нужный выход, предел вызовов payout, payout. Возвращает: (вход, выход на нём) или None. Ошибок нет.
pub fn fit(want: U256, iters: usize, payout: impl Fn(U256) -> Option<U256>) -> Option<(U256, U256)> {
    if want.is_zero() {
        return None;
    }
    let mut f = Probe { pay: payout, left: iters, want, best: None };
    let _ = f.solve();
    f.best
}

/// Счётчик вызовов прямой формулы и лучший найденный достаточный вход.
struct Probe<F> {
    pay: F,
    left: usize,
    want: U256,
    best: Option<(U256, U256)>,
}

impl<F: Fn(U256) -> Option<U256>> Probe<F> {
    /// Один прямой расчёт. Возвращает: Err(()) — предел вызовов исчерпан; Ok(выход или None). Ошибок иных нет.
    fn at(&mut self, x: U256) -> Result<Option<U256>, ()> {
        if self.left == 0 {
            return Err(());
        }
        self.left -= 1;
        let y = (self.pay)(x);
        if let Some(v) = y
            && v >= self.want
            && self.best.is_none_or(|b| x < b.0)
        {
            self.best = Some((x, v));
        }
        Ok(y)
    }

    /// Обе фазы (см. fit). Err — предел вызовов исчерпан (итог — best).
    fn solve(&mut self) -> Result<(), ()> {
        let want = self.want;
        let two = U256::from(2);
        let k = U256::from(1024);
        // Фаза 1: точка с выходом, затем секущая.
        let Some((mut x0, mut y0)) = exact_out_start::find(want, |x| self.at(x))? else {
            return Ok(());
        };
        // Старт может быть далеко за ответом (выход упёрся в запас пула — плато): вход уменьшается в 1024 раза, пока выход
        // не станет меньше нужного; нижняя точка — опора пропорции.
        while y0 >= want && x0 > U256::ONE {
            let t = (x0 / k).max(U256::ONE);
            match self.at(t)? {
                Some(v) if v >= want => (x0, y0) = (t, v),
                Some(v) if !v.is_zero() => {
                    (x0, y0) = (t, v);
                    break;
                }
                _ => break,
            }
        }
        // Пропорция от опорной точки, затем секущая. Отказ — пропорция перескочила запас пула (опорный выход в 1–2 единицы даёт
        // её с ошибкой в разы) или вход мал: шаг к последней точке с выходом вдвое короче. cap — наименьший вход с отказом сверху.
        let mut cap = None;
        let mut x1 = x0.saturating_mul(want).div_ceil(y0).max(U256::ONE);
        let y1 = loop {
            let gap = x1.abs_diff(x0);
            let Some(v1) = self.at(x1)? else {
                let above = x1 > x0;
                if above {
                    cap = Some(x1);
                }
                let half = gap / two;
                if half.is_zero() {
                    break None;
                }
                x1 = if above { x0 + half } else { x0 - half };
                continue;
            };
            if v1 == y0 || gap <= U256::ONE {
                break Some(v1);
            }
            // x2 = x1 + (want − y1)·(x1 − x0)/(y1 − y0), округление от x1 в сторону шага.
            let (dy_up, need_up) = (v1 > y0, want > v1);
            let q = (want.abs_diff(v1).saturating_mul(gap)).div_ceil(v1.abs_diff(y0));
            // Знак шага = знак произведения трёх разностей.
            let up = need_up ^ (x1 > x0) ^ dy_up;
            let mut x2 = if up { x1.saturating_add(q) } else { x1.saturating_sub(q).max(U256::ONE) };
            if let Some(c) = cap.filter(|c| x2 >= *c) {
                x2 = x1 + c.saturating_sub(x1) / two;
            }
            if x2 == x1 {
                break Some(v1);
            }
            (x0, y0) = (x1, v1);
            x1 = x2;
        };
        let (x, y) = y1.map_or((x0, y0), |v| (x1, v));
        // Фаза 2: скобка галопом и деление пополам. unit — 1/1024 входа, который стоит одна единица выхода.
        let unit = (x / want.saturating_mul(k)).max(U256::ONE);
        let (mut lo, mut hi);
        if y >= want {
            hi = x;
            let mut step = unit;
            loop {
                if hi <= step {
                    lo = U256::ZERO;
                    break;
                }
                let t = hi - step;
                match self.at(t)? {
                    Some(v) if v >= want => {
                        hi = t;
                        step = step.saturating_mul(two);
                    }
                    _ => {
                        lo = t;
                        break;
                    }
                }
            }
        } else {
            lo = x;
            let mut step = unit;
            loop {
                let mut t = lo.saturating_add(step);
                if let Some(c) = cap.filter(|c| t >= *c) {
                    t = lo + c.saturating_sub(lo) / two;
                }
                if t == lo {
                    return Ok(());
                }
                match self.at(t)? {
                    None => {
                        cap = Some(t);
                        step = (step / U256::from(4)).max(U256::ONE);
                    }
                    Some(v) if v >= want => {
                        hi = t;
                        break;
                    }
                    Some(_) => {
                        lo = t;
                        step = step.saturating_mul(two);
                    }
                }
            }
        }
        while hi - lo > unit {
            let m = lo + (hi - lo) / two;
            if self.at(m)?.is_some_and(|v| v >= want) {
                hi = m;
            } else {
                lo = m;
            }
        }
        Ok(())
    }
}
