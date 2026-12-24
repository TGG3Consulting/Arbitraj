//! Файл: tests/exact_out_common/old.rs
//! Что делает: подбор входа под точный выход, каким он был до решения 620 (quote/exact_out_fit.rs на 6b51ce32e^, дословно), —
//! эталон сравнения с нынешним (quote/exact_out_search.rs). В боте не используется.
//! Кто вызывает: tests/bsc_dex_exact_out_fit_509.rs. От чего зависит: нет.

use alloy_primitives::U256;

/// Подбор наименьшего входа x с payout(x) ≥ want (payout — прямая формула; None — обмен невозможен).
/// Фаза 1 — секущая по двум последним точкам (старт: want и пропорция) до окрестности ответа; фаза 2 — «галоп» шагами
/// 1, 2, 4, … от найденной точки до скобки [мало, достаточно] и деление пополам до соседних входов. Все вызовы payout —
/// в пределе `iters`; предел кончился — наименьший найденный достаточный вход.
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
        // Фаза 1: точка с ненулевым выходом (вход 0-выхода растёт, отказа — уменьшается), затем секущая.
        let (mut x0, mut y0) = (want, self.at(want)?);
        loop {
            match y0 {
                Some(v) if !v.is_zero() => break,
                Some(_) => x0 = x0.saturating_mul(U256::from(1024)),
                None => x0 /= two,
            }
            if x0.is_zero() {
                return Ok(());
            }
            y0 = self.at(x0)?;
        }
        let mut y0 = y0.unwrap_or_default();
        // Старт может быть далеко за ответом (выход упёрся в запас пула — плато): вход уменьшается в 1024 раза, пока выход
        // не станет меньше нужного; нижняя точка — опора пропорции.
        let k = U256::from(1024);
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
        // Пропорция от опорной точки.
        let mut x1 = x0.saturating_mul(want).div_ceil(y0).max(U256::ONE);
        let mut y1 = self.at(x1)?;
        while let Some(v1) = y1 {
            if v1 == y0 || x1.abs_diff(x0) <= U256::ONE {
                break;
            }
            // x2 = x1 + (want − y1)·(x1 − x0)/(y1 − y0), округление от x1 в сторону шага.
            let (dy_up, need_up) = (v1 > y0, want > v1);
            let q = (want.abs_diff(v1).saturating_mul(x1.abs_diff(x0))).div_ceil(v1.abs_diff(y0));
            // Знак шага = знак произведения трёх разностей.
            let up = need_up ^ (x1 > x0) ^ dy_up;
            let x2 = if up { x1.saturating_add(q) } else { x1.saturating_sub(q).max(U256::ONE) };
            if x2 == x1 {
                break;
            }
            (x0, y0) = (x1, v1);
            x1 = x2;
            y1 = self.at(x1)?;
        }
        let x = if y1.is_some() { x1 } else { x0 };
        let y = if y1.is_some() { y1 } else { Some(y0) };
        // Фаза 2: скобка галопом и деление пополам.
        let (mut lo, mut hi);
        if y.is_some_and(|v| v >= want) {
            hi = x;
            let mut step = U256::ONE;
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
            let mut step = U256::ONE;
            loop {
                let t = lo.saturating_add(step);
                match self.at(t)? {
                    None => return Ok(()),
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
        while hi - lo > U256::ONE {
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
