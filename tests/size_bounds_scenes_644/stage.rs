//! Файл: tests/size_bounds_scenes_644/stage.rs
//! Что делает: придуманный рынок для сверки границ (решение 644): стакан в 40 уровней, один или два пула x·y = k (сделка
//! делится между ними по 5 %, газ — за каждый пул), минимумы биржи и вывода, глубина DEX меньше бюджета у четверти сцен.
//! Данные придуманы нарочно: на записях таких сочетаний мало. Числа — из генератора с постоянным началом.
//! Кто вызывает: tests/size_bounds_scenes_644/market.rs (расчёт), tests/size_bounds_scenes_644.rs.

use rust_decimal::Decimal;
use rust_decimal::prelude::FromPrimitive;

use super::Rng;

pub fn dec(x: f64) -> Decimal {
    Decimal::from_f64(x).unwrap().round_dp(12)
}

pub type Level = (Decimal, Decimal);

/// Проход стакана: (сумма, худшая цена). None — глубины нет.
pub fn walk(book: &[Level], qty: Decimal) -> Option<Level> {
    let (mut left, mut sum) = (qty, Decimal::ZERO);
    for (price, size) in book {
        let take = left.min(*size);
        sum += take * price;
        left -= take;
        if left.is_zero() {
            return Some((sum, *price));
        }
    }
    None
}

#[derive(Clone)]
pub struct Market {
    pub book: Vec<Level>,
    /// Пулы: запас монеты, запас валюты, комиссия.
    pub pools: Vec<(Decimal, Decimal, Decimal)>,
    pub step: Decimal,
    /// Наименьшие объём и сумма ордера, вывод (или депозит).
    pub min: (Decimal, Decimal, Decimal),
    pub fee: Decimal,
    pub gas: Decimal,
    pub fixed: Decimal,
    pub cap: Decimal,
    /// На DEX продажа (иначе покупка).
    pub sells: bool,
    /// Спрошено котировок DEX.
    pub asked: u32,
}

impl Market {
    pub fn new(r: &mut Rng) -> Self {
        let price = r.log(0.0005, 5.0);
        let unit = 50.0 / price;
        let sells = r.unit() < 0.6;
        let side = if sells { 1.0 } else { -1.0 };
        let mut at = price;
        let mut book = vec![];
        for _ in 0..40 {
            book.push((dec(at), dec(unit * r.log(0.02, 1.0)).round_dp(4)));
            at *= 1.0 + side * r.log(0.0003, 0.006);
        }
        let edge = if sells {
            r.range(0.995, 1.03)
        } else {
            r.range(0.97, 1.005)
        };
        let pools = (0..r.pick(2) + 1).map(|_| {
            let coins = unit * r.log(5.0, 400.0);
            let cash = coins * price * edge * r.range(0.995, 1.005);
            let fee = [0.0005, 0.003, 0.01][r.pick(3)];
            (dec(coins), dec(cash), dec(fee))
        });
        let pools = pools.collect();
        let least = unit * r.log(0.002, 0.3);
        let shallow = r.unit() < 0.25;
        Self {
            book,
            pools,
            step: [dec(0.0001), dec(0.01), dec(0.1), Decimal::ONE][r.pick(4)],
            min: (dec(least * r.unit()), dec(r.range(0.5, 5.0)), dec(least)),
            fee: dec(0.0005),
            gas: dec(r.range(0.02, 0.12)),
            fixed: dec(r.range(0.0, 0.2)),
            cap: if shallow {
                dec(unit * r.log(0.05, 2.0))
            } else {
                Decimal::MAX
            },
            sells,
            asked: 0,
        }
    }

    /// Лучшая цена покупки — оценка наибольшего объёма, как у ядра.
    pub fn price(&self) -> Decimal {
        let (coins, cash, _) = self.pools[0];
        if self.sells {
            self.book[0].0
        } else {
            cash / coins
        }
    }

    /// Чистая сумма DEX на объём: продажа — выручка минус газ, покупка — вложение плюс газ. None — пула не хватает.
    pub fn dex(&self, qty: Decimal) -> Option<Decimal> {
        let one = |i: usize, q: Decimal| {
            let (coins, cash, fee) = self.pools[i];
            let keep = Decimal::ONE - fee;
            if self.sells {
                Some(cash * q * keep / (coins + q * keep))
            } else {
                (q * Decimal::TWO < coins).then(|| cash * q / (coins - q) / keep)
            }
        };
        let gas = if self.sells { -self.gas } else { self.gas };
        let mut all: Vec<Decimal> = (0..self.pools.len())
            .filter_map(|i| Some(one(i, qty)? + gas))
            .collect();
        for k in (1..20).filter(|_| self.pools.len() > 1) {
            let first = qty * Decimal::new(k * 5, 2);
            let both = one(0, first).zip(one(1, qty - first));
            all.extend(both.map(|(a, b)| a + b + gas * Decimal::TWO));
        }
        let all = all.into_iter();
        if self.sells { all.max() } else { all.min() }
    }
}
