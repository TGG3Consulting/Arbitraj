//! Файл: core/size_loss.rs
//! Что делает: решение 644, часть Б — короткая проверка убытка: хватает ли нескольких полных расчётов («свидетелей») на
//! отрезке объёмов, чтобы сказать «проходящего объёма нет». Биржевая сторона, вывод, запас и пороги — точно, по границе
//! bound.rs на одном снимке стакана; сторона DEX между соседними свидетелями — двумя прямыми:
//! - средняя цена DEX с объёмом не улучшается: сумма растёт не быстрее, чем от левого свидетеля по его цене;
//! - DEX → продажа: чистая выручка меньшего объёма не больше, чем у правого свидетеля; покупка: чистая цена большего
//!   объёма не меньше, чем у левого.
//!
//! Выше последнего свидетеля — до бюджета, там только цена. Это посылка о маршрутизаторе, а не доказательство: он делит
//! объём жадно, и газ между свидетелями может быть больше. Поэтому запас — GAS_MARGIN наибольших газов маршрута, а решение
//! остаётся за полным подбором (size_loss_run.rs только считает).
//! Кто вызывает: core/size_loss_run.rs, тесты.
//! От чего зависит: core/{bound, size_upper, size_branch, costs_types, dirctx}.rs. Настройки: нет.

use rust_decimal::Decimal;

use super::bound::{Bound, Buy};
use super::costs::Calc;
use super::dirctx::DirCtx;
use super::size_upper::{Line, Upper};
use super::types::{CostKind, PoolRef, RouteMode};

/// Запас в газах маршрута (замечание 3 критики 644: не меньше двух).
const GAS_MARGIN: Decimal = Decimal::TWO;

/// Сколько объёмов в проверке: от наибольшего вниз по равному отношению до наименьшего (оба конца уже посчитаны).
const VOLUMES: u32 = 4;

/// Объёмы проверки (номера шагов) по возрастанию, без повторов. Принимает: границы подбора. Ошибок нет.
pub fn volumes(lo: u64, hi: u64) -> Vec<u64> {
    let (lo, hi) = (lo.max(1), hi.max(1));
    let share = lo as f64 / hi as f64;
    let last = VOLUMES - 1;
    let at = |i: u32| (hi as f64 * share.powf(f64::from(i) / f64::from(last))).round() as u64;
    let mut out: Vec<u64> = (1..last).map(at).filter(|n| *n > lo && *n < hi).collect();
    out.extend([lo, hi]);
    out.sort_unstable();
    out.dedup();
    out
}

/// Сторона DEX одного полного расчёта.
#[derive(Debug, Clone, PartialEq)]
pub struct Witness {
    /// Объём покупки и объём, который прошёл через DEX (продажа — приход).
    pub qty: Decimal,
    pub units: Decimal,
    /// Выручка (продажа) или вложение (покупка) без газа, в валюте учёта.
    pub cash: Decimal,
    /// Газ обмена, разрешения и чаевые.
    pub gas: Decimal,
    /// Затраты перевода стороны DEX: у всех объёмов одни, в границу 372 не входят.
    pub fixed: Decimal,
    /// Тот же газ в монете газа и цена его единицы (монета / единицы газа маршрута): курс и цена газа меняются сами.
    pub coin: Decimal,
    pub tariff: Option<Decimal>,
    /// Режим и пулы маршрута DEX; None и пусто — котировка без маршрута.
    pub mode: Option<RouteMode>,
    pub pools: Vec<PoolRef>,
}

impl Witness {
    /// Из полного расчёта. Принимает: расчёт, на DEX ли продажа. None — у затраты нет цены. Ошибок нет.
    pub fn of(c: &Calc, sells: bool) -> Option<Self> {
        let (own, moves) = if sells {
            ("B", "возврат USDT")
        } else {
            ("A", "перевод")
        };
        let [mut gas, mut fixed, mut coin, mut swap] = [Decimal::ZERO; 4];
        for l in c.costs.iter().filter(|l| !l.in_price && !l.in_qty) {
            if l.stage == own {
                gas += l.usdt?;
                coin += l.amount;
                if l.kind == CostKind::Gas {
                    swap += l.amount;
                }
            } else if l.stage == moves && l.kind == CostKind::TransferGas {
                fixed += l.usdt?;
            }
        }
        let (units, cash, quote) = if sells {
            (c.sell_qty, c.proceeds, &c.sell_quote)
        } else {
            (c.qty, c.invested, &c.buy_quote)
        };
        let route = quote.route.as_ref();
        let ok = units > Decimal::ZERO && cash > Decimal::ZERO;
        ok.then_some(Self {
            qty: c.qty,
            units,
            cash,
            gas,
            fixed,
            coin,
            tariff: route.and_then(|r| swap.checked_div(r.gas_units.into())),
            mode: route.map(|r| r.mode),
            pools: route.map_or(vec![], |r| {
                let hops = r.legs.iter().flat_map(|l| &l.hops);
                hops.map(|h| h.pool.clone()).collect()
            }),
        })
    }

    /// Цену дал не свой маршрутизатор по пулам (RFQ, слот строителя, поручение, ордер книги): посылка не о нём. Ошибок нет.
    pub fn foreign(&self) -> bool {
        let own = |m| matches!(m, RouteMode::Direct | RouteMode::Smart | RouteMode::Graph);
        self.mode.is_some_and(|m| !own(m))
    }

    /// Чистая сумма: продажа — выручка минус газ, покупка — вложение плюс газ. Ошибок нет.
    pub fn net(&self, sells: bool) -> Decimal {
        if sells {
            self.cash - self.gas
        } else {
            self.cash + self.gas
        }
    }

    /// Сумма за единицу при газе `most` — не лучше неё цена больших объёмов. None — не считается.
    pub fn rate(&self, sells: bool, most: Decimal) -> Option<Decimal> {
        let cash = if sells {
            self.net(true) + most
        } else {
            self.net(false) - most
        };
        cash.checked_div(self.units).filter(|r| *r > Decimal::ZERO)
    }
}

/// Прямые стороны DEX справа от свидетеля `w` при множителе суммы k (size_branch.rs dex_k). Ошибок нет: None — переполнение.
fn lines(
    sells: bool,
    k: Decimal,
    (w, next): (&Witness, Option<&Witness>),
    most: Decimal,
) -> Option<Vec<Line>> {
    let sign = if sells { k } else { -k };
    let mut out = vec![Line {
        slope: sign.checked_mul(w.rate(sells, most)?)?,
        add: -most,
    }];
    let flat = if sells { next } else { Some(w) };
    if let Some(f) = flat {
        out.push(Line {
            slope: Decimal::ZERO,
            add: sign.checked_mul(f.net(sells))?,
        });
    }
    Some(out)
}

/// Наибольший газ среди свидетелей. Ошибок нет.
pub fn most_gas(w: &[Witness]) -> Decimal {
    w.iter().map(|x| x.gas).max().unwrap_or_default()
}

/// Что делает: хватает ли свидетелей (см. шапку). Принимает: границу 372 на снимке стакана (курс DEX в ней — любой),
/// контекст, на DEX ли продажа, свидетелей по возрастанию объёма, объём покупки, больше которого не пустит бюджет, пороги
/// (прибыль, %). Возвращает: true — ни один объём порогов не прошёл бы; None — посчитать нельзя. Ошибок нет.
pub fn enough(
    base: &Bound,
    cx: &DirCtx,
    sells: bool,
    w: &[Witness],
    end: Decimal,
    (usd, pct): (Decimal, Decimal),
) -> Option<bool> {
    let most = most_gas(w);
    let margin = most.checked_mul(GAS_MARGIN)?;
    let fixed = w.iter().map(|x| x.fixed).min()?;
    for (i, x) in w.iter().enumerate() {
        let next = w.get(i + 1);
        let mut b = base.clone();
        b.fixed = b.fixed.checked_add(fixed)?;
        if !sells {
            // Нижняя граница вложения для порога %.
            b.buy = Buy::Dex {
                rho: Decimal::ONE.checked_div(x.rate(false, most)?)?,
            };
        }
        let mut up = Upper::new(b, cx, Decimal::ZERO)?;
        for br in &mut up.branches {
            br.lines = lines(sells, br.dex_k(), (x, next), most)?;
        }
        let to = next.map_or(end, |n| n.qty).max(x.qty);
        let top = up.max(x.qty, to, Some(pct))?;
        let below = |v: Decimal, min: Decimal| v.checked_add(margin).is_some_and(|v| v < min);
        if !below(top.u, usd) && !top.v.is_some_and(|v| below(v, Decimal::ZERO)) {
            return Some(false);
        }
    }
    Some(true)
}
