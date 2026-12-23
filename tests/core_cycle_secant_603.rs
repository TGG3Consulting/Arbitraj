//! Файл: tests/core_cycle_secant_603.rs
//! Что проверяет: решение 603 (t159 рев.1, Т7) — верх прибыли цикла DEX ↔ DEX по секущим (core/size_secant.rs,
//! cycle_topup.rs) на записанных пулах двух блоков (tests/cycle_common):
//! - между посчитанными точками подбора расчёт на случайных входах не выше верха ни по выходу, ни по прибыли — без
//!   займа и с комиссией займа 0,05 % и 0,3 % (правка Р6: секущие — по выходу без комиссии);
//! - сверка без новых расчётов (audit) нарушений не находит, а испорченную точку находит;
//! - добор: подбор без сетки и уточнения проходящего не видит — search находит его не больше чем за N расчётов; порог
//!   выше лучшей прибыли — «доказано»; record и проходящий с первого раза — подбор до знака прежний;
//! - отказ NoRoute ниже исполненного входа — «слишком мал»; повтор пула — верх не строится; proof в JSON не пишется.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{cycle_topup, cycle_curve, size_secant}, quote/cycle_proof.rs, tests/cycle_common.

mod cycle_common;
mod route_common;
mod size_common;

use arb::core::cycle_curve::refuse;
use arb::core::cycle_topup::run;
use arb::core::size::{Curve, Fail, Found, Params};
use arb::core::size_mode::{Mode, Rule};
use arb::core::size_search::search;
use arb::core::types::CycleQuote;
use arb::venues::bsc_dex::quote::cycle_proof;
use arb::venues::bsc_dex::quote::flash_book::Fee;
use arb::venues::bsc_dex::quote::route_calc::Leg;
use cycle_common::{RecCycle, Scene, params};
use rust_decimal::Decimal;

fn curve<'a>(s: &'a Scene, legs: &'a [Leg], cost: Decimal, fee: Fee) -> RecCycle<'a> {
    RecCycle {
        ctx: s.ctx(),
        legs,
        cost,
        fee,
        loan_in_goal: true,
        evals: 0,
    }
}

fn rule(mode: Mode, extra: u32) -> Rule {
    Rule {
        mode,
        gap: Some(Decimal::new(5, 2)),
        extra: Some(extra),
        need: None,
    }
}

fn json(f: &Found<CycleQuote>) -> String {
    format!("{} {:?}", serde_json::to_string(&f.choice).unwrap(), f.best)
}

#[tokio::test]
async fn output_between_points_is_under_secants() {
    let s = Scene::load().await;
    let (mut checked, mut tight, mut worst) = (0, 0, Decimal::ZERO);
    for k in [1, 100, 1000] {
        for (name, legs) in s.cycles(k) {
            for fee in [Fee::Zero, Fee::Bps(5), Fee::Bps(30)] {
                for budget in [1_000u32, 50_000] {
                    let mut c = curve(&s, &legs, Decimal::new(3, 2), fee);
                    let p = params(budget.into());
                    let base = search(&mut c, &p).await.expect("подбор");
                    let (f, dots) = run(&mut c, &p, rule(Mode::Record, 8))
                        .await
                        .expect("подбор");
                    assert_eq!(json(&f), json(&base), "{name}: record меняет подбор");
                    // Один и тот же пул в обеих ногах — верха нет.
                    let Some((sec, _)) = dots else {
                        assert_eq!(name, "V3 → V3");
                        continue;
                    };
                    assert!(sec.slack < Decimal::new(1, 9), "{name}: {}", sec.slack);
                    let (n, near, bad) = sec.audit();
                    assert!(n > 5 && bad.is_none(), "{name} ÷{k}: {bad:?}");
                    tight += usize::from(near.is_some_and(|g| g <= Decimal::new(5, 5)));
                    for i in 0..sec.dots.len() - 1 {
                        let (a, b) = (sec.dots[i], sec.dots[i + 1]);
                        let gap = sec.gap(i).expect("верх участка");
                        for part in [1u32, 13, 37, 50, 71, 99] {
                            let x = a.x + (b.x - a.x) * Decimal::from(part) / Decimal::ONE_HUNDRED;
                            let q = c.at(x.round_dp(9)).await.expect("внутри отрезка");
                            let (l, r) = sec.lines(i, q.qty).expect("секущие");
                            assert!(q.data.output <= l.min(r), "{name} ÷{k} {x}: выход выше");
                            if let Some(g) = gap {
                                assert!(q.profit <= g.u, "{name} ÷{k} {x}: прибыль выше {g:?}");
                            }
                            checked += 1;
                        }
                    }
                    let top = sec
                        .top()
                        .unwrap()
                        .map_or(Decimal::ZERO, |g| g.u - f.best.profit);
                    worst = worst.max(top);
                }
            }
        }
    }
    println!("сверено {checked}, тесных подборов {tight}, недобор без добора {worst}");
    assert!(checked > 5_000 && tight > 0);
    assert!(worst < Decimal::new(5, 1), "секущие слишком слабы: {worst}");
}

/// Подбор почти без точек: сетки и уточнения нет.
fn poor(budget: u32, min: Decimal) -> Params {
    let mut p = params(budget.into());
    (p.grid_points, p.refine_steps) = (0, 0);
    p.ext.min_usd = Some(min);
    p
}

#[tokio::test]
async fn topup_finds_or_proves() {
    let s = Scene::load().await;
    let (mut found, mut proved) = (0, 0);
    for k in [100, 1000] {
        for (name, legs) in s.cycles(k) {
            let mut c = curve(&s, &legs, Decimal::ONE, Fee::Bps(5));
            let best = search(&mut c, &params(50_000.into()))
                .await
                .expect("подбор")
                .best
                .profit;
            let min = best * Decimal::new(99, 2);
            let first = search(&mut c, &poor(50_000, min)).await.expect("подбор");
            if name == "V3 → V3" || best <= Decimal::ZERO || first.best.profit >= min {
                continue;
            }
            for (m, extra) in [(Mode::Record, 40), (Mode::Search, 40)] {
                let before = c.evals;
                let p = poor(50_000, min);
                let (f, _) = run(&mut c, &p, rule(m, extra)).await.expect("подбор");
                let spent = c.evals - before;
                let (a, b) = (first.best.profit, f.best.profit);
                println!("{name} ÷{k} {m:?}: {a} → {b} за {spent}");
                if m == Mode::Record {
                    assert_eq!(json(&f), json(&first), "record добирает");
                } else {
                    assert!(f.best.profit >= min, "{name} ÷{k}: добор не нашёл {min}");
                    assert_eq!(f.choice.profit, f.best.profit);
                    assert!(spent <= first.choice.evals + extra, "расчётов {spent}");
                    found += 1;
                }
            }
            // Порог выше лучшей прибыли на всём отрезке — добор кончается доказательством, лучшее прежнее.
            let p = {
                let mut p = params(50_000.into());
                p.ext.min_usd = Some(best + Decimal::ONE);
                p
            };
            let base = search(&mut c, &p).await.unwrap();
            let before = c.evals;
            let (f, _) = run(&mut c, &p, rule(Mode::Search, 40)).await.unwrap();
            assert_eq!(json(&f), json(&base), "{name}: отказ меняет итог");
            proved += usize::from(c.evals - before == base.choice.evals);
        }
    }
    println!("найдено добором {found}, доказано без расчётов {proved}");
    assert!(found >= 3 && proved >= 3);
}

#[tokio::test]
async fn audit_sees_a_broken_point_and_repeat_has_no_proof() {
    let s = Scene::load().await;
    let (_, legs) = s.cycles(100).remove(1);
    let mut c = curve(&s, &legs, Decimal::ZERO, Fee::Zero);
    let (f, dots) = run(&mut c, &params(5_000.into()), rule(Mode::Record, 1))
        .await
        .unwrap();
    let (mut sec, kinds) = dots.unwrap();
    assert_eq!(kinds, vec!["v3"]);
    let i = sec.dots.len() / 2;
    sec.dots[i].out += Decimal::ONE;
    assert!(sec.audit().2.is_some(), "испорченная точка не замечена");
    let twice = [legs[0].clone(), legs[1].clone(), legs[0].clone()];
    assert!(cycle_proof::build(s.ctx(), &twice).is_none(), "пул дважды");
    assert!(
        cycle_proof::of(s.ctx(), &legs).is_none(),
        "size.bound_mode не задана"
    );
    let text = serde_json::to_string(&f.best.data).unwrap();
    assert!(!text.contains("proof"), "{text}");
}

#[test]
fn no_route_below_the_done_input_is_too_small() {
    let (one, two) = (Decimal::ONE, Decimal::TWO);
    assert!(matches!(
        refuse(Some(two), one, "x".into()),
        Fail::TooSmall(_)
    ));
    assert!(matches!(
        refuse(Some(one), two, "x".into()),
        Fail::TooLarge(_)
    ));
    assert!(matches!(refuse(None, one, "x".into()), Fail::TooLarge(_)));
}
