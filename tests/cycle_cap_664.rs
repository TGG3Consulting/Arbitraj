//! Файл: tests/cycle_cap_664.rs
//! Что проверяет: решение 664 — потолок входа круга DEX ↔ DEX в миллион не прячет лучший вход. Круги длины 2 и 3 от WETH, USDC и
//! USDT по записанным парам Uniswap V2 Ethereum (tests/data/universe_rate_640, 6291 пара), у которых курс круга выше 1:
//! - сигнал (quote/cycle_opt.rs pick): при потолках 50, 1 000 и 1 000 000 USD прибыль не ниже плотной сетки по степеням (40 точек на
//!   порядок) больше чем на цент, расчётов не больше прежних 62. Прежний тернарный поиск при 1 000 000 теряет круги с прибылью
//!   больше доллара — его копия здесь;
//! - сделка (core/cycle_near.rs): бюджет 1 000 000, шаг 1 USD — прибыль в 1 % от лучшей и при 12 шагах бисекции; прежний общий
//!   поиск (size_search.rs) теряет;
//! - круг ёмкостью 100 USD под миллионом при 12 шагах и одной пробе: общий поиск границ не находит, подбор идёт от входа сигнала.
//!
//! Условное: газ круга 0,2 USD. Кто вызывает: cargo test. От чего зависит: tests/cycle_cap_common, arb::core::{cycle_near, size_search}, quote/cycle_opt.rs.

mod cycle_cap_common;

use arb::core::size::{Curve, Fail, Params, Point};
use arb::core::size_extra::Extra;
use arb::core::{cycle_near, size_search};
use arb::venues::bsc_dex::quote::cycle_opt::pick;
use cycle_cap_common::{Loop, loops, pairs};
use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

const STEPS: u64 = 30;
const MILLION: u32 = 1_000_000;

/// Прежний поиск сигнала (до 664): тернарный по длине отрезка. Прибыль, USD.
fn ternary(c: &Loop, cap: Decimal) -> Decimal {
    let (three, mut lo, mut hi) = (Decimal::from(3), Decimal::ZERO, cap);
    for _ in 0..STEPS {
        let (m1, m2) = (lo + (hi - lo) / three, hi - (hi - lo) / three);
        match (c.gain(m1), c.gain(m2)) {
            (Some(a), Some(b)) if a < b => lo = m1,
            (Some(_), _) => hi = m2,
            (None, _) => hi = m1,
        }
    }
    [(lo + hi) / Decimal::TWO, cap].into_iter().filter_map(|x| c.gain(x)).max().unwrap() * c.usd
}

/// Новый поиск сигнала: (вход, прибыль в USD, расчётов).
fn best(c: &Loop, cap: Decimal) -> (Decimal, Decimal, u32) {
    let mut n = 0;
    let eval = |x: Decimal| {
        n += 1;
        c.gain(x).map(|g| (x, g))
    };
    let (x, g) = pick(cap, STEPS, eval, |p| p.1).unwrap();
    (x, g * c.usd, n)
}

#[test]
fn signal_input_is_found_under_any_ceiling() {
    let pairs = pairs();
    let all = loops(&pairs);
    assert!(all.len() > 1000, "кругов записи {}", all.len());
    for cap in [50, 1000, MILLION] {
        let mut lost = 0;
        for c in &all {
            let cap = Decimal::from(cap) / c.usd;
            let (top, (x, got, n)) = (c.dense(cap), best(c, cap));
            assert!(got >= top - Decimal::new(1, 2), "{:?}: вход {x}, прибыль {got}, на сетке {top}", c.steps);
            assert!(n <= 62, "расчётов {n}");
            lost += u32::from(top > Decimal::ONE && ternary(c, cap) <= Decimal::ZERO);
        }
        assert_eq!(lost > 0, cap == MILLION, "потолок {cap}: прежний поиск потерял кругов {lost}");
    }
}

struct Deal<'a>(&'a Loop<'a>);

#[async_trait::async_trait]
impl Curve for Deal<'_> {
    type Data = ();

    async fn at(&mut self, qty: Decimal) -> Result<Point<()>, Fail> {
        let g = self.0.gain(qty).ok_or_else(|| Fail::TooLarge("вход меньше единицы".into()))?;
        let profit = g * self.0.usd - Decimal::new(2, 1);
        Ok(Point { qty, invested: qty * self.0.usd, arrive: qty, profit, data: () })
    }
}

/// Параметры сделки: бюджет 1 000 000 USD, шаг 1 USD; `near` — вход сигнала.
fn params(usd: Decimal, bisect_steps: u32, near: Option<Decimal>) -> Params {
    let budget = Decimal::from(MILLION);
    Params {
        step: Decimal::ONE / usd,
        budget,
        guess: budget / usd,
        buy_breaks: vec![],
        sell_breaks: vec![],
        bisect_steps,
        grid_points: 10,
        refine_steps: 30,
        tolerance_pct: Decimal::new(5, 1),
        max_evals: 300,
        par_points: 1,
        bisect_probes: 1,
        early_floor: None,
        reuse: false,
        par_blocked: false,
        ext: Extra { near, ..Default::default() },
    }
}

#[tokio::test]
async fn deal_input_is_refined_under_a_million() {
    let pairs = pairs();
    let all = loops(&pairs);
    for bisect in [12, 30] {
        let (mut seen, mut lost) = (0, 0);
        for c in &all {
            let (x, _, _) = best(c, Decimal::from(MILLION) / c.usd);
            let n = (x * c.usd).floor().to_u64().unwrap().max(1);
            let mut d = Deal(c);
            let mut top = Decimal::ZERO;
            for k in [n, n + 1] {
                top = top.max(d.at(Decimal::from(k) / c.usd).await.map_or(Decimal::ZERO, |p| p.profit));
            }
            if top < Decimal::new(3, 1) {
                continue;
            }
            seen += 1;
            let old = size_search::search(&mut d, &params(c.usd, bisect, None)).await.unwrap();
            let new = cycle_near::search(&mut d, &params(c.usd, bisect, Some(x))).await.unwrap();
            let (got, evals) = (new.best.profit, new.choice.evals);
            assert!(got >= top * Decimal::new(99, 2), "{:?}: {got} против {top}", c.steps);
            assert_eq!((new.choice.qty, new.choice.profit), (new.best.qty, got));
            assert!(evals <= old.choice.evals + 31, "расчётов {evals}, было {}", old.choice.evals);
            lost += u32::from(old.best.profit < top * Decimal::new(98, 2));
        }
        assert!(seen > 20 && lost > 0, "кругов {seen}, прежний поиск потерял {lost}");
    }
}

/// Круг, который пропускает не больше 100 USD: выше шаг не исполним целиком.
struct Narrow<'a>(Deal<'a>);

#[async_trait::async_trait]
impl Curve for Narrow<'_> {
    type Data = ();

    async fn at(&mut self, qty: Decimal) -> Result<Point<()>, Fail> {
        if qty * self.0.0.usd > Decimal::ONE_HUNDRED {
            return Err(Fail::TooLarge("ёмкость круга".into()));
        }
        self.0.at(qty).await
    }
}

#[tokio::test]
async fn signal_input_survives_when_bounds_are_not_found() {
    let pairs = pairs();
    let mut seen = 0;
    for c in &loops(&pairs) {
        let (x, got, _) = best(c, Decimal::ONE_HUNDRED / c.usd);
        if got < Decimal::ONE {
            continue;
        }
        seen += 1;
        let mut d = Narrow(Deal(c));
        assert!(size_search::search(&mut d, &params(c.usd, 12, None)).await.is_err(), "прежний поиск нашёл границы");
        let new = cycle_near::search(&mut d, &params(c.usd, 12, Some(x))).await.expect("вход сигнала");
        // Лучшее на шагах сделки, а не на самом входе сигнала: у трёх кругов записи он 0,002, 0,107 и 0,326 USD — меньше шага в 1 USD.
        let n = (x * c.usd).floor().to_u64().unwrap().max(1);
        let mut top = Decimal::ZERO;
        for k in [n, n + 1] {
            top = top.max(d.at(Decimal::from(k) / c.usd).await.map_or(Decimal::ZERO, |p| p.profit));
        }
        assert!(new.best.profit >= top * Decimal::new(99, 2), "{:?}: {} против {top}", c.steps, new.best.profit);
        assert!(new.choice.min_qty <= new.choice.qty && new.choice.qty <= new.choice.max_qty);
    }
    assert!(seen > 10, "кругов {seen}");
}
