//! Файл: tests/size_bounds_scenes_644.rs
//! Что проверяет: решение 644 — границы по правилам против прежних на придуманных сценах, где записей мало. Генератор с
//! постоянным началом: прогон всегда один и тот же.
//! - 3000 рынков (stage.rs, market.rs): границы и отказы те же, ни один принятый не потерян, котировок DEX меньше;
//! - узкий пик на малой доле бюджета (peak.rs, замечание 1 критики 644): без уточнения у лучшей точки (size_peaks.rs
//!   near_best) терялись десятки принятых из тысяч;
//! - отказ DEX посреди отрезка: потерянных принятых не больше 5 из 1000 сцен, ни один не хуже больше чем на 0,05 USDT;
//!   лучший объём сразу над отказом находится.
//!
//! Порог — прибыль больше нуля. Кто вызывает: cargo test. От чего зависит: arb::core::{size_search, size_rules}.

#[path = "size_bounds_scenes_644/market.rs"]
mod market;
#[path = "size_bounds_scenes_644/peak.rs"]
mod peak;
#[path = "size_bounds_scenes_644/rng.rs"]
mod rng;
#[path = "size_bounds_scenes_644/stage.rs"]
mod stage;

use arb::core::size::{Curve, Params};
use arb::core::size_search::search;
use market::Market;
use peak::{Peak, TOP};
pub use rng::Rng;
use rust_decimal::Decimal;
use rust_decimal::prelude::FromPrimitive;

/// Параметры живого бота 24.12.
fn params(step: Decimal, budget: Decimal, guess: Decimal, breaks: Vec<Decimal>) -> Params {
    Params {
        step,
        budget,
        guess,
        buy_breaks: breaks,
        sell_breaks: vec![],
        bisect_steps: 12,
        grid_points: 16,
        refine_steps: 30,
        tolerance_pct: Decimal::ONE,
        max_evals: 300,
        par_points: 4,
        bisect_probes: 3,
        early_floor: None,
        reuse: false,
        par_blocked: false,
        ext: Default::default(),
    }
}

/// Итог подбора: границы и лучшая прибыль или текст отказа; сколько котировок DEX.
type Got = Result<([Decimal; 2], Decimal), String>;

/// Прежний подбор и подбор с границами по правилам на копиях сцены.
fn both<C: Curve + Clone>(c: &C, p: &Params) -> [(Got, C); 2] {
    let run = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    [false, true].map(|on| {
        let (mut c, mut p) = (c.clone(), p.clone());
        p.ext.by_rules = on;
        let r = run.block_on(search(&mut c, &p));
        let r = r.map(|f| ([f.choice.min_qty, f.choice.max_qty], f.best.profit));
        (r.map_err(|e| e.to_string()), c)
    })
}

/// Сверка по сценам.
#[derive(Default, Debug)]
struct Sum {
    accepted: u32,
    /// Принят прежним, а новым нет; наоборот.
    lost: u32,
    found: u32,
    worse: u32,
    most: Decimal,
    /// Наибольшее ухудшение среди принятых прежним (стал отказом — вся его прибыль) и итог по всем сценам, USDT.
    drop: Decimal,
    gain: Decimal,
    dex: [u32; 2],
}

impl Sum {
    fn add(&mut self, old: &Got, new: &Got, dex: [u32; 2]) {
        let profit = |g: &Got| g.as_ref().map_or(Decimal::MIN, |x| x.1);
        let (a, b) = (profit(old), profit(new));
        let zero = Decimal::ZERO;
        self.accepted += u32::from(a > zero);
        self.lost += u32::from(a > zero && b <= zero);
        self.found += u32::from(a <= zero && b > zero);
        if b < a {
            self.worse += 1;
            self.most = self.most.max(if b == Decimal::MIN { a } else { a - b });
        }
        let (was, now) = (a.max(zero), b.max(zero));
        self.drop = self.drop.max(was - now);
        self.gain += now - was;
        self.dex[0] += dex[0];
        self.dex[1] += dex[1];
    }
}

#[test]
fn three_thousand_markets_keep_bounds() {
    let (mut r, mut sum) = (Rng::new(0x9e37_79b9_7f4a_7c15), Sum::default());
    for i in 0..3000 {
        let m = Market::new(&mut r);
        let budget = Decimal::from(50);
        let mut at = Decimal::ZERO;
        let breaks = m.book.iter().map(|l| {
            at += l.1;
            at
        });
        let breaks = if m.sells { breaks.collect() } else { vec![] };
        let p = params(m.step, budget, budget / m.price(), breaks);
        let [(old, a), (new, b)] = both(&m, &p);
        let edge = |g: &Got| g.as_ref().map(|x| x.0).map_err(String::clone);
        assert_eq!(edge(&old), edge(&new), "рынок {i}");
        sum.add(&old, &new, [a.asked, b.asked]);
    }
    println!("рынки: {sum:?}");
    assert_eq!(sum.lost, 0, "{sum:?}");
    assert!(sum.most < Decimal::new(5, 3), "{sum:?}");
    assert!(sum.dex[1] * 100 < sum.dex[0] * 75, "{sum:?}");
}

/// Узкие пики: сцен `n` при бюджете и постоянных затратах; уровни стакана — случайные.
fn peaks(n: u32, budget: f64, fixed: f64, hole: bool) -> Sum {
    let (mut r, mut sum) = (Rng::new(0x5851_f42d_4c95_7f2d), Sum::default());
    for i in 0..n {
        let mut c = Peak::new(&mut r, budget, fixed);
        if hole {
            c = c.with_hole(&mut r);
        }
        let mut at = 0.0;
        let levels = (0..if i % 2 == 0 { 20 } else { 0 }).map(|_| {
            at -= (1.0 - r.unit()).ln() * TOP * 0.05;
            Decimal::from_f64(at.floor()).unwrap()
        });
        let levels = levels.collect();
        let top = Decimal::from_f64(TOP).unwrap();
        let p = params(Decimal::ONE, top, top * Decimal::new(1002, 3), levels);
        let [(old, a), (new, b)] = both(&c, &p);
        sum.add(&old, &new, [a.asked, b.asked]);
    }
    println!("пики {budget} / {fixed}, дыра {hole}: {sum:?}");
    sum
}

#[test]
fn narrow_peaks_are_not_lost() {
    for (budget, fixed) in [(1000.0, 0.1), (50.0, 0.5)] {
        let s = peaks(2000, budget, fixed, false);
        assert!(s.lost <= s.found + 1, "{s:?}");
        assert!(s.dex[1] * 100 < s.dex[0] * 70, "{s:?}");
    }
}

#[test]
fn gap_in_the_middle_loses_few() {
    for (budget, fixed) in [(1000.0, 0.1), (50.0, 0.5)] {
        let s = peaks(1000, budget, fixed, true);
        // Сейчас потеряно 3 и 2, хуже до 0,0067 и 0,033 USDT: сетка ложится на больший отрезок. Пока края у отказа не
        // уточнялись (near_best брал концами только допустимые точки), было до 0,381.
        assert!(s.lost <= 5, "{s:?}");
        assert!(s.drop < Decimal::new(5, 2), "{s:?}");
        assert!(s.gain > Decimal::ZERO, "{s:?}");
    }
}

/// Лучший объём стоит первым над отказом DEX, а отказ начинается у нижней границы: сетка туда не попадает, находит его только
/// уточнение у края.
#[test]
fn best_volume_right_above_the_gap_is_found() {
    let mut c = Peak::above_gap();
    let top = Decimal::from_f64(TOP).unwrap();
    let mut p = params(Decimal::ONE, top, top * Decimal::new(1002, 3), vec![]);
    p.ext.by_rules = true;
    let run = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let found = run.block_on(search(&mut c, &p)).unwrap();
    // Наибольшая прибыль — 0,2 USDT на объёме 30 001; ширина уточнения — 5 % объёма.
    let qty = found.best.qty;
    assert!(
        qty > Decimal::from(30_000) && qty < Decimal::from(31_600),
        "{qty}"
    );
    assert!(found.best.profit > Decimal::new(18, 2), "{:?}", found.best);
}
