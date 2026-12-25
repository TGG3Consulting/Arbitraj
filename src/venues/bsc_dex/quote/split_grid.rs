//! Файл: venues/bsc_dex/quote/split_grid.rs
//! Что делает: решение 666 — шаги, которыми сплит раздаёт объём, без потери знаков. Decimal хранит 28–29 цифр: дробь
//! вроде 7,62 / 0,7 занимает их все, и сумма нескольких долей выходила на единицу последнего знака меньше запроса —
//! ядро принимало это за нехватку глубины. Здесь шаг не мельче последнего знака, который помещается у самого запроса, а
//! последний шаг забирает весь остаток. Все доли и остаток — целое число таких знаков и не больше запроса, поэтому каждое
//! сложение и вычитание точное. Шаг, который и так ложится на эту сетку, не меняется.
//! Кто вызывает: quote/{graph_split, graph_split_step, smart}.rs. От чего зависит: num.rs, quote/direct.rs (ceil_units).

use rust_decimal::Decimal;

use super::super::super::num;
use super::super::direct::ceil_units;

/// Шаги одного сплита.
pub struct Grid {
    unit: Decimal,
    /// Сколько шагов в объёме: 100 / smart.split_step_pct вверх до целого.
    count: Decimal,
    done: Decimal,
}

impl Grid {
    /// Принимает: объём, шаг и его долю в процентах (> 0). Ошибок нет.
    pub fn new(qty: Decimal, unit: Decimal, step_pct: Decimal) -> Self {
        let mut wide = qty;
        // rescale останавливается на наибольшем числе знаков, при котором запрос ещё помещается.
        wide.rescale(Decimal::MAX_SCALE);
        // trunc_with_scale дописывает нули и там, где резать нечего, — такой шаг не трогаем: вид чисел прежний.
        let unit = match unit.scale() > wide.scale() {
            true => unit.trunc_with_scale(wide.scale()),
            false => unit,
        };
        let count = Decimal::ONE_HUNDRED.checked_div(step_pct);
        Self {
            unit: if unit.is_zero() { qty } else { unit },
            count: count.map_or(Decimal::MAX, |c| c.ceil()),
            done: Decimal::ZERO,
        }
    }

    /// Следующий шаг при остатке `left`. Ошибок нет.
    pub fn next(&mut self, left: Decimal) -> Decimal {
        self.done += Decimal::ONE;
        if self.done >= self.count && left > self.unit {
            left
        } else {
            self.unit.min(left)
        }
    }
}

/// Количество вверх до целой единицы токена; None — оно и так целое (или не переводится в единицы). Ошибок нет.
pub fn up(v: Decimal, decimals: u8) -> Option<Decimal> {
    let u = num::to_decimal(ceil_units(v, decimals)?, decimals)?;
    (u > v).then_some(u)
}

/// Количество вниз до целой единицы токена. Ошибок нет.
pub fn down(v: Decimal, decimals: u8) -> Option<Decimal> {
    num::to_decimal(num::to_units(v, decimals)?, decimals)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Объёмы живых отказов и сетка q / 0,7: 2–5 долей, шаги по очереди и подряд — сумма ровно запрос.
    #[test]
    fn shares_add_up_to_the_request() {
        let h = Decimal::new(7, 1);
        for pct in [1u32, 5, 7, 10, 30, 33, 50, 100].map(Decimal::from) {
            for c in (422..=50_000i64)
                .step_by(97)
                .chain([762, 9340, 11_475, 16_382])
            {
                let qty = Decimal::new(c, 2) / h;
                for n in 2..=5usize {
                    for block in [1usize, 3] {
                        let mut grid = Grid::new(qty, qty * pct / Decimal::ONE_HUNDRED, pct);
                        let (mut left, mut got, mut k) = (qty, vec![Decimal::ZERO; n], 0);
                        while left > Decimal::ZERO {
                            let step = grid.next(left);
                            got[k / block % n] += step;
                            left -= step;
                            k += 1;
                        }
                        assert_eq!(got.iter().sum::<Decimal>(), qty, "{pct} % {n} {block}");
                        assert_eq!(Decimal::from(k), (Decimal::ONE_HUNDRED / pct).ceil());
                    }
                }
            }
        }
    }

    /// Объём с короткой дробью: шаги те же, что без сетки.
    #[test]
    fn short_numbers_keep_their_steps() {
        let (qty, pct) = (Decimal::new(761, 2), Decimal::TEN);
        let unit = qty * pct / Decimal::ONE_HUNDRED;
        let mut grid = Grid::new(qty, unit, pct);
        let mut left = qty;
        while left > Decimal::ZERO {
            let step = grid.next(left);
            assert_eq!(step.to_string(), unit.to_string());
            left -= step;
        }
        assert_eq!(up(qty, 18), None);
        assert_eq!(up(Decimal::new(15, 1), 0), Some(Decimal::TWO));
        assert_eq!(down(Decimal::new(15, 1), 0), Some(Decimal::ONE));
    }
}
