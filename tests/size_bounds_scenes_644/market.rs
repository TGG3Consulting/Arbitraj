//! Файл: tests/size_bounds_scenes_644/market.rs
//! Что делает: расчёт объёма на придуманном рынке (stage.rs) в порядке costs.rs и проба без DEX — кривая подбора.
//! Кто вызывает: tests/size_bounds_scenes_644.rs.

use arb::core::size::{Curve, Fail, Point};
use arb::core::size_rules::Rule;
use async_trait::async_trait;
use rust_decimal::Decimal;

pub use super::stage::Market;
use super::stage::{Level, dec, walk};

impl Market {
    /// Расчёт объёма в порядке costs.rs. Проба (`probe`) останавливается перед DEX: Ok(None); на покупке DEX берёт цену
    /// наибольшего объёма `full`.
    fn count(
        &mut self,
        q: Decimal,
        budget: Decimal,
        probe: bool,
        full: Option<Level>,
    ) -> Result<Option<Point<Level>>, Fail> {
        let small = |t: &str| Err(Fail::TooSmall(format!("{q}: {t}")));
        let large = |t: &str| Err(Fail::TooLarge(format!("{q}: {t}")));
        let (min_qty, min_sum, min_move) = self.min;
        let one = Decimal::ONE;
        if !self.sells {
            let cost = match full.filter(|_| probe) {
                Some((qty, cost)) => cost * q / qty,
                None => {
                    self.asked += 1;
                    match self.dex(q).filter(|_| q <= self.cap) {
                        Some(c) => c,
                        None => return large("глубина DEX"),
                    }
                }
            };
            let spend = cost * dec(1.01);
            if spend > budget {
                return Err(Fail::OverBudget(format!("{q}: бюджет")));
            }
            if q < min_move {
                return small("депозит");
            }
            let Some((sum, worst)) = walk(&self.book, q) else {
                return large("стакан");
            };
            if q < min_qty || q * worst < min_sum {
                return small("ордер");
            }
            let profit = sum * (one - self.fee) - cost - self.fixed;
            return Ok((!probe).then_some(point(q, spend, q, profit, cost)));
        }
        let Some((sum, worst)) = walk(&self.book, q) else {
            return large("стакан");
        };
        if q < min_qty || q * worst < min_sum {
            return small("ордер");
        }
        let spend = q * worst * (one + self.fee);
        if spend > budget {
            return Err(Fail::OverBudget(format!("{q}: бюджет")));
        }
        if q < min_move {
            return small("вывод");
        }
        if probe {
            return Ok(None);
        }
        let arrive = q - min_move * dec(0.1);
        self.asked += 1;
        if arrive > self.cap {
            return large("глубина DEX");
        }
        self.asked += 1;
        let cost = sum * (one + self.fee);
        let profit = self.dex(arrive).unwrap() - cost - self.fixed;
        Ok(Some(point(q, spend, arrive, profit, cost)))
    }
}

fn point(
    qty: Decimal,
    invested: Decimal,
    arrive: Decimal,
    profit: Decimal,
    cost: Decimal,
) -> Point<Level> {
    Point {
        qty,
        invested,
        arrive,
        profit,
        data: (qty, cost),
    }
}

#[async_trait]
impl Curve for Market {
    type Data = Level;

    async fn at(&mut self, q: Decimal) -> Result<Point<Level>, Fail> {
        self.count(q, Decimal::MAX, false, None).map(Option::unwrap)
    }

    async fn rules(&mut self, q: Decimal, budget: Decimal, full: Option<&Level>) -> Option<Rule> {
        if !self.sells && full.is_none() {
            return None;
        }
        let verdict = self.count(q, budget, true, full.copied()).map(|_| ());
        let quotes = match (self.sells, &verdict) {
            (true, Ok(())) => 2,
            (true, Err(_)) => 0,
            (false, _) => 1,
        };
        Some(Rule { verdict, quotes })
    }
}
