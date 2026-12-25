//! Файл: tests/size_bounds_scenes_644/peak.rs
//! Что делает: сцены критика 644 — биржа → DEX, у пула узкая выгодная часть на 0,5–50 % бюджета, дальше цена падает двумя
//! ступенями; есть и сцены, где DEX отказывает посреди отрезка (дыра). Объём — в миллионных долях бюджета.
//! Кто вызывает: tests/size_bounds_scenes_644.rs.

use arb::core::size::{Curve, Fail, Point};
use arb::core::size_rules::Rule;
use async_trait::async_trait;
use rust_decimal::Decimal;
use rust_decimal::prelude::{FromPrimitive, ToPrimitive};

use super::Rng;

/// Шагов в бюджете.
pub const TOP: f64 = 1_000_000.0;

#[derive(Clone)]
pub struct Peak {
    /// Бюджет и постоянные затраты, USDT.
    pub budget: f64,
    pub fixed: f64,
    /// Концы выгодной части и второй ступени, наклоны, кривизна, газ второй ступени.
    ends: (f64, f64),
    slopes: (f64, f64, f64),
    bend: f64,
    gas: f64,
    pub hole: Option<(f64, f64)>,
    pub asked: u32,
}

impl Peak {
    pub fn new(r: &mut Rng, budget: f64, fixed: f64) -> Self {
        let first = budget * 10f64.powf(r.range(-2.3, -0.3));
        let gain = r.range(1.2, 2.5) * fixed / first;
        let fall = r.range(0.3, 3.0) * gain;
        Self {
            budget,
            fixed,
            ends: (first, first * r.range(1.5, 6.0)),
            slopes: (gain, fall, fall * r.range(1.0, 4.0)),
            bend: r.range(0.0, 0.4) * gain / first,
            gas: fixed * [0.0, 0.0, 0.2, 0.5][r.pick(4)],
            hole: None,
            asked: 0,
        }
    }

    pub fn with_hole(mut self, r: &mut Rng) -> Self {
        let from = TOP * 10f64.powf(r.range(-1.8, -0.2));
        self.hole = Some((from, (from * r.range(1.2, 6.0)).min(TOP * 0.98)));
        self
    }

    /// Бюджет 1000, выгодны первые 20 USDT, а DEX отказывает от наименьшего объёма (5 USDT) до 30: лучший объём — первый над
    /// отказом, дальше прибыль только падает и у 50 USDT кончается.
    pub fn above_gap() -> Self {
        Self {
            budget: 1000.0,
            fixed: 0.1,
            ends: (20.0, 1000.0),
            slopes: (0.02, 0.01, 0.01),
            bend: 0.0,
            gas: 0.0,
            hole: Some((0.0, 30_000.0)),
            asked: 0,
        }
    }

    /// Наименьший объём — 5 USDT.
    fn rule(&self, n: f64) -> Result<(), Fail> {
        if n > TOP {
            return Err(Fail::OverBudget(format!("{n}: бюджет")));
        }
        if n < (5.0 / self.budget * TOP).floor() {
            return Err(Fail::TooSmall(format!("{n}: минимум")));
        }
        Ok(())
    }

    fn profit(&self, x: f64) -> f64 {
        let ((c, c2), (gain, fall, more)) = (self.ends, self.slopes);
        let a = x.min(c);
        let mut out = gain * a - self.bend * a * a / 2.0 - self.fixed;
        if x > c {
            out -= fall * (x.min(c2) - c) + self.gas;
        }
        if x > c2 {
            out -= more * (x - c2);
        }
        out
    }
}

#[async_trait]
impl Curve for Peak {
    type Data = ();

    async fn at(&mut self, q: Decimal) -> Result<Point<()>, Fail> {
        let n = q.to_f64().unwrap();
        self.rule(n)?;
        self.asked += 2;
        if self.hole.is_some_and(|(a, b)| a <= n && n <= b) {
            return Err(Fail::TooLarge(format!("{n}: пути нет")));
        }
        let x = n * self.budget / TOP;
        Ok(Point {
            qty: q,
            invested: q,
            arrive: q,
            profit: Decimal::from_f64(self.profit(x)).unwrap(),
            data: (),
        })
    }

    async fn rules(&mut self, q: Decimal, _: Decimal, _: Option<&()>) -> Option<Rule> {
        let verdict = self.rule(q.to_f64().unwrap());
        let quotes = if verdict.is_ok() { 2 } else { 0 };
        Some(Rule { verdict, quotes })
    }
}
