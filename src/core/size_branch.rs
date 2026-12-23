//! Файл: core/size_branch.rs
//! Что делает: одна ветвь верха прибыли (решение 602, size_upper.rs): граница 372 со своей долей выручки и вложения и
//! прямыми стороны DEX (верх курса ρ с наименьшим газом обмена и касательные адаптера). Вклад стороны DEX — наименьшая
//! из прямых slope·x + add; x — приход на B (продажа на DEX) или объём покупки (покупка на DEX).
//! Кто вызывает: core/size_upper.rs, core/size_topup.rs.
//! От чего зависит: core/bound.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use super::bound::{Bound, Buy, Sell};

/// Прямая стороны DEX: вклад в прибыль (±κ·сумма − газ) не больше slope·x + add.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Line {
    pub slope: Decimal,
    pub add: Decimal,
}

/// Ветвь верха: граница со своей долей выручки (Bound.kappa), доля вложения и прямые стороны DEX.
#[derive(Debug, Clone)]
pub struct Branch {
    pub bound: Bound,
    /// Множитель вложения C: 1 (U₁) или 1 − d (U₂).
    pub cost_k: Decimal,
    /// Прямые стороны DEX (биржа ↔ биржа — пусто).
    pub lines: Vec<Line>,
}

/// Сторона DEX — продажа (true) или покупка; None — биржа ↔ биржа. Ошибок нет.
pub fn dex_sell(b: &Bound) -> Option<bool> {
    match (&b.buy, &b.sell) {
        (Buy::Dex { .. }, _) => Some(false),
        (_, Sell::Dex { .. }) => Some(true),
        _ => None,
    }
}

impl Branch {
    /// Множитель суммы DEX в этой ветви: продажа — kappa, покупка — cost_k. Ошибок нет.
    pub fn dex_k(&self) -> Decimal {
        match dex_sell(&self.bound) {
            Some(true) => self.bound.kappa,
            _ => self.cost_k,
        }
    }

    /// Прямая ρ с газом `gas` (≥ 0). None — биржа ↔ биржа или переполнение.
    pub(super) fn rho_line(&self, gas: Decimal) -> Option<Line> {
        let slope = match (&self.bound.buy, &self.bound.sell) {
            (Buy::Dex { rho }, _) => -self.cost_k.checked_div(*rho)?,
            (_, Sell::Dex { rho }) => self.bound.kappa.checked_mul(*rho)?,
            _ => return None,
        };
        Some(Line { slope, add: -gas })
    }

    /// Вклад стороны DEX в x — наименьшая прямая. None — прямых нет или переполнение.
    fn dex(&self, x: Decimal) -> Option<Decimal> {
        let mut out: Option<Decimal> = None;
        for l in &self.lines {
            let v = l.slope.checked_mul(x)?.checked_add(l.add)?;
            out = Some(out.map_or(v, |o| o.min(v)));
        }
        out
    }

    /// U ветви в q с запасом округления и нижняя граница вложения. None — переполнение.
    pub fn at(&self, q: Decimal) -> Option<(Decimal, Decimal)> {
        let b = &self.bound;
        let (c, fee) = b.cost(q)?;
        let s = b.arr(q)?;
        let side = dex_sell(b);
        let gain = match side {
            Some(true) => self.dex(s)?,
            _ => b.kappa.checked_mul(b.revenue(s)?)?,
        };
        let spent = match side {
            Some(false) => self.dex(q)?,
            _ => -self.cost_k.checked_mul(c)?,
        };
        let u = gain
            .checked_add(spent)?
            .checked_sub(fee)?
            .checked_sub(b.fixed)?;
        let size = c.abs().checked_add(gain.abs())?.checked_add(spent.abs())?;
        Some((u.checked_add(size.checked_mul(guard())?)?, c))
    }

    /// Изломы ветви от пересечений прямых DEX (объёмы покупки). None — переполнение или приход не обратить.
    pub(super) fn crossings(&self, out: &mut Vec<Decimal>) -> Option<()> {
        let sell = dex_sell(&self.bound) == Some(true);
        for (i, a) in self.lines.iter().enumerate() {
            for b in &self.lines[..i] {
                let d = a.slope.checked_sub(b.slope)?;
                if d.is_zero() {
                    continue;
                }
                let x = b.add.checked_sub(a.add)?.checked_div(d)?;
                out.push(if sell { self.bound.q_for(x)? } else { x });
            }
        }
        Some(())
    }
}

/// Доля запаса округления (как bound.rs u_at). Ошибок нет.
pub(super) fn guard() -> Decimal {
    Decimal::new(1, Decimal::MAX_SCALE / 2)
}

impl Branch {
    /// Что делает: точка стороны DEX и всё остальное верха в q: (x, U без вклада DEX). Нужна, чтобы спросить у адаптера
    /// касательную «не выше порога − остальное». None — биржа ↔ биржа или переполнение.
    pub fn rest(&self, q: Decimal) -> Option<(Decimal, Decimal)> {
        let x = match dex_sell(&self.bound)? {
            true => self.bound.arr(q)?,
            false => q,
        };
        Some((x, self.at(q)?.0.checked_sub(self.dex(x)?)?))
    }
}
