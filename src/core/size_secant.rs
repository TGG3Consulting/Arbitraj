//! Файл: core/size_secant.rs
//! Что делает: решение 603 (t159 рев.1, теорема 6 с правкой Р6 критики) — верх прибыли цикла DEX ↔ DEX между уже
//! посчитанными входами. Выход цикла F(x) БЕЗ комиссии займа вогнут и не убывает, расчёт f отстаёт от него не больше
//! чем на Δ (gateway: CycleProof.slack). Для соседних точек a < b < t < c < d:
//!   f(t) ≤ min( f_b + Δ + (f_b + Δ − f_a)/(b − a)·(t − b),  f_c + Δ − (f_d − f_c − Δ)/(d − c)·(c − t) );
//! слева точка (0, 0) есть всегда, справа без d — f_c + Δ. Затраты — наименьшие из посчитанных (газ и чаевые от входа
//! не зависят, газ разрешения с входом только добавляется).
//! Комиссия займа — отдельно. Кредитор — дешевейший из тех, у кого хватает (quote/flash_pick.rs), поэтому ставка с суммой
//! не падает и меняется только на пределах кредиторов (CycleQuote.loan_limits): участок режется ими на куски, внутри
//! куска ставка одна. Последний кусок — ставка правой точки, прочие — не меньше ставки левой. Из ставки вычтена единица
//! округления комиссии вверх.
//! Кто вызывает: core/cycle_topup.rs, тесты.
//! От чего зависит: core/types (CycleQuote).
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::CycleQuote;

/// Посчитанная точка: номер шага, вход, выход, ставка займа снизу (доля входа; режим кошелька — 0).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Dot {
    pub n: u64,
    pub x: Decimal,
    pub out: Decimal,
    pub rate: Decimal,
}

/// Точки одного состояния пулов и постоянные верха.
#[derive(Debug, Clone)]
pub struct Secant {
    /// Рабочий вход — у лучшей точки.
    pub work: Decimal,
    pub dots: Vec<Dot>,
    pub slack: Decimal,
    /// Наименьшие затраты посчитанных точек, базовая монета.
    pub cost: Decimal,
    /// Пределы кредиторов займа по возрастанию (режим кошелька — пусто).
    pub limits: Vec<Decimal>,
    /// Курс базы: наибольший и наименьший (верх берёт больший для прибыли, меньший для убытка).
    pub usd: (Decimal, Decimal),
}

/// Участок: верх прибыли (валюта сети), вход, где он достигнут, номера шагов соседей.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Gap {
    pub u: Decimal,
    pub at: Decimal,
    pub a: u64,
    pub b: u64,
}

impl Secant {
    /// Что делает: собирает точки того же состояния пулов и той же книги займа, что у лучшей. Принимает: лучшую, точки
    /// (номер шага, расчёт) по возрастанию. Возвращает: None — верх не строится. Ошибок нет.
    pub fn new<'a>(
        best: &CycleQuote,
        all: impl Iterator<Item = (u64, &'a CycleQuote)>,
    ) -> Option<Self> {
        let proof = best.proof.as_ref()?;
        let mut s = Self {
            work: best.input,
            dots: vec![],
            slack: proof.slack,
            cost: best.cost_base,
            limits: best.loan_limits.clone(),
            usd: (best.base_usdt, best.base_usdt),
        };
        let same = |q: &CycleQuote| {
            let stamp = q.proof.as_ref().is_some_and(|p| p.stamp == proof.stamp);
            stamp && q.loan_limits == best.loan_limits && q.input > Decimal::ZERO
        };
        for (n, q) in all.filter(|(_, q)| same(q)) {
            let fee = q.loan_fee_base;
            let rate = (fee - Decimal::new(1, fee.scale()))
                .max(Decimal::ZERO)
                .checked_div(q.input)?;
            s.dots.push(Dot {
                n,
                x: q.input,
                out: q.output,
                rate,
            });
            s.cost = s.cost.min(q.cost_base);
            s.usd = (s.usd.0.max(q.base_usdt), s.usd.1.min(q.base_usdt));
        }
        (!s.dots.is_empty()).then_some(s)
    }

    /// Точка слева от i-й: посчитанная или (0, 0). Ошибок нет.
    fn before(&self, i: usize) -> (Decimal, Decimal) {
        i.checked_sub(1)
            .map_or((Decimal::ZERO, Decimal::ZERO), |j| {
                (self.dots[j].x, self.dots[j].out)
            })
    }

    /// Верх ВЫХОДА в t между точками i и i + 1: (секущая слева, секущая справа). None — переполнение.
    pub fn lines(&self, i: usize, t: Decimal) -> Option<(Decimal, Decimal)> {
        let (b, c) = (self.dots[i], self.dots.get(i + 1)?);
        let (ax, af) = self.before(i);
        let rise = (b.out + self.slack - af).checked_div(b.x - ax)?;
        let left = rise.checked_mul(t - b.x)?.checked_add(b.out + self.slack)?;
        let right = match self.dots.get(i + 2) {
            // Наклон со знаком (Р6): выход без комиссии не убывает, но из-за допуска секущая может пойти вниз.
            Some(d) => {
                let fall = (d.out - c.out - self.slack).checked_div(d.x - c.x)?;
                (c.out + self.slack).checked_sub(fall.checked_mul(c.x - t)?)?
            }
            None => c.out + self.slack,
        };
        Some((left, right))
    }

    /// Прибыль (валюта сети) при выходе out на входе t со ставкой займа rate; затраты — наименьшие. None — переполнение.
    fn profit(&self, t: Decimal, out: Decimal, rate: Decimal) -> Option<Decimal> {
        let net = (out - t - self.cost).checked_sub(rate.checked_mul(t)?)?;
        net.checked_mul(if net > Decimal::ZERO {
            self.usd.0
        } else {
            self.usd.1
        })
    }

    /// Верх прибыли между точками i и i + 1: по кускам между пределами кредиторов — концы и пересечение секущих.
    /// None — переполнение; Some(None) — соседние шаги.
    pub fn gap(&self, i: usize) -> Option<Option<Gap>> {
        let (b, c) = (self.dots[i], *self.dots.get(i + 1)?);
        if c.n - b.n <= 1 {
            return Some(None);
        }
        let mut cuts = vec![b.x];
        cuts.extend(self.limits.iter().copied().filter(|l| *l > b.x && *l < c.x));
        cuts.push(c.x);
        let mut best: Option<(Decimal, Decimal)> = None;
        for (k, w) in cuts.windows(2).enumerate() {
            let rate = if k + 2 == cuts.len() { c.rate } else { b.rate };
            let (l0, r0) = self.lines(i, w[0])?;
            let (l1, r1) = self.lines(i, w[1])?;
            let mut pts = vec![w[0], w[1]];
            let (d0, d1) = (l0 - r0, l1 - r1);
            if !d0.is_zero() && !d1.is_zero() && d0.is_sign_negative() != d1.is_sign_negative() {
                pts.push(w[0] + (w[1] - w[0]).checked_mul(d0.checked_div(d0 - d1)?)?);
            }
            for t in pts {
                let (l, r) = self.lines(i, t)?;
                let u = self.profit(t, l.min(r), rate)?;
                if best.is_none_or(|x| u > x.0) {
                    best = Some((u, t));
                }
            }
        }
        best.map(|(u, at)| {
            Some(Gap {
                u,
                at,
                a: b.n,
                b: c.n,
            })
        })
    }

    /// Участок с наибольшим верхом. Возвращает: Ok(None) — все точки соседние. Ошибки: переполнение.
    pub fn top(&self) -> Result<Option<Gap>, String> {
        let mut out: Option<Gap> = None;
        for i in 0..self.dots.len().saturating_sub(1) {
            let g = self
                .gap(i)
                .ok_or("верх цикла не вычисляется (переполнение)")?;
            if let Some(g) = g.filter(|g| out.is_none_or(|o| g.u > o.u)) {
                out = Some(g);
            }
        }
        Ok(out)
    }

    /// Что делает: сверка без новых расчётов — каждая внутренняя точка против секущих по остальным. Возвращает: сколько
    /// сверено, запас верха у рабочего входа (верх − выход, базовая монета; None — он крайний) и первую точку выше
    /// верха: (вход, выход, верх).
    pub fn audit(&self) -> (u32, Option<Decimal>, Option<(Decimal, Decimal, Decimal)>) {
        let (mut n, mut near, mut bad) = (0, None, None);
        for i in 1..self.dots.len().saturating_sub(1) {
            let mut rest = self.clone();
            let x = rest.dots.remove(i);
            if let Some((l, r)) = rest.lines(i - 1, x.x) {
                n += 1;
                if x.x == self.work {
                    near = Some(l.min(r) - x.out);
                }
                if x.out > l.min(r) && bad.is_none() {
                    bad = Some((x.x, x.out, l.min(r)));
                }
            }
        }
        (n, near, bad)
    }
}
