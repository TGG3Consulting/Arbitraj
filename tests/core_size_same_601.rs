//! Файл: tests/core_size_same_601.rs
//! Что проверяет: сторож Т4 (t159 рев.1) — настройки t159 не заданы ⇒ подбор объёма прежний до знака: сверка с дословной
//! копией подбора ветки 7c508a512 (tests/size_base) на записанных данных — стакан и пул CAKE в обе стороны
//! (tests/size_common) и циклы DEX ↔ DEX на пулах двух блоков (tests/cycle_common). Сверяются ВСЕ посчитанные точки (по
//! порядку номеров шагов, с причинами отказов), лучшая точка, сводка JSON, признаки раннего выхода, срока и порога %:
//! - по одной точке и пачками (336), с полом раннего выхода (337) ниже и выше лучшей прибыли, с истёкшим мягким сроком
//!   (345), с порогом %, при малом size.max_evals и невозможном бюджете;
//! - задана только size.early_check_steps (600) без запаса 337 — тоже прежний;
//! - текст отказа раннего выхода без size.early_check_steps — прежний.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{size_search, size_memo, size_early}, tests/{size_base, size_common, cycle_common}.

mod cycle_common;
mod route_common;
mod size_base;
mod size_common;

use std::fmt::Debug;
use std::time::Instant;

use arb::core::size::{Curve, Params};
use arb::core::size_memo::Memo;
use arb::core::size_search::search_in;
use arb::venues::bsc_dex::quote::flash_book::Fee;
use cycle_common::{RecCycle, Scene};
use rust_decimal::Decimal;
use size_common::Rec;
use size_common::curve::{Dir, RecCurve};

/// Подбор новым кодом и эталоном на одной кривой. Возвращает: два описания (все точки и итог). Ошибок нет.
async fn both<C: Curve>(c: &mut C, p: &Params) -> (String, String)
where
    C::Data: Debug,
{
    let new = {
        let mut m = memo(c, p);
        let r = search_in(&mut m, p).await.map(|f| {
            let json = serde_json::to_string(&f.choice).unwrap();
            let rest = (f.early, f.late, f.pct_moved, f.fallback);
            format!("{:?} {json} {rest:?}", f.best)
        });
        format!("{r:?} {:?}", m.map)
    };
    let mut m = memo(c, p);
    let r = size_base::search_in(&mut m, p).await.map(|f| {
        let json = serde_json::to_string(&f.choice).unwrap();
        let rest = (f.early, f.late, f.pct_moved, f.fallback);
        format!("{:?} {json} {rest:?}", f.best)
    });
    (new, format!("{r:?} {:?}", m.map))
}

fn memo<'a, C: Curve>(c: &'a mut C, p: &Params) -> Memo<'a, C> {
    Memo::new(c, p.step, p.budget, p.max_evals)
        .with_share(p.par_points, p.reuse)
        .with_gate(p.ext.min_usd, p.ext.min_pct)
}

/// Лучшая прибыль эталона (нет допустимых объёмов — 0). Ошибок нет.
async fn top<C: Curve>(c: &mut C, p: &Params) -> Decimal {
    let mut m = memo(c, p);
    let r = size_base::search_in(&mut m, p).await;
    r.map(|f| f.best.profit).unwrap_or_default()
}

/// Варианты параметров вокруг основы. Принимает: основу, лучшую прибыль. Ошибок нет.
fn variants(base: &Params, best: Decimal) -> Vec<Params> {
    let mut out = Vec::new();
    for par in [1, 4] {
        for floor in [
            None,
            Some(best - Decimal::new(1, 3)),
            Some(best + Decimal::ONE),
        ] {
            for max in [base.max_evals, 25] {
                let mut p = base.clone();
                (p.par_points, p.early_floor, p.max_evals) = (par, floor, max);
                out.push(p.clone());
                p.ext.min_usd = Some(best - Decimal::ONE);
                p.ext.deadline = Some(Instant::now());
                out.push(p.clone());
                p.ext.deadline = None;
                p.ext.min_pct = Some(Decimal::ZERO);
                out.push(p);
            }
        }
        let mut only = base.clone();
        (only.par_points, only.ext.check_steps) = (par, Some(8));
        out.push(only);
        let mut poor = base.clone();
        (poor.par_points, poor.budget) = (par, Decimal::new(1, 6));
        out.push(poor);
    }
    out
}

#[tokio::test]
async fn venues_search_is_the_same() {
    let rec = Rec::load("same-601").await;
    let mut n = 0;
    for dir in [Dir::DexToBingx, Dir::BingxToDex] {
        for budget in [20u32, 200, 1000] {
            let base = size_common::params(&rec, dir, budget.into());
            let mut c = RecCurve {
                rec: &rec,
                dir,
                slip: Decimal::ONE,
            };
            let best = top(&mut c, &base).await;
            for p in variants(&base, best) {
                let (new, old) = both(&mut c, &p).await;
                assert_eq!(new, old, "{dir:?} {budget}: {p:?}");
                n += 1;
            }
        }
    }
    assert!(n > 200, "сверок мало: {n}");
}

#[tokio::test]
async fn cycle_search_is_the_same() {
    let s = Scene::load().await;
    for k in [1, 1000] {
        for (name, legs) in s.cycles(k) {
            for (fee, cost) in [(Fee::Zero, Decimal::new(5, 2)), (Fee::Bps(5), Decimal::ONE)] {
                let base = cycle_common::params(Decimal::from(50_000));
                let mut c = RecCycle {
                    ctx: s.ctx(),
                    legs: &legs,
                    cost,
                    fee,
                    loan_in_goal: true,
                    evals: 0,
                };
                let best = top(&mut c, &base).await;
                for p in variants(&base, best) {
                    let (new, old) = both(&mut c, &p).await;
                    assert_eq!(new, old, "{name} ÷{k}: {p:?}");
                }
            }
        }
    }
}

#[tokio::test]
async fn early_reason_text_is_the_same() {
    use arb::core::size_early::{MARGIN, reason};
    use arb::settings::scope::Scope;
    let ctx = route_common::ctx().await;
    let set = ctx.settings.set(
        MARGIN,
        Scope::Global,
        Some(serde_json::json!("0.5")),
        "тест",
    );
    set.await.unwrap();
    let text = reason(
        &ctx.settings,
        Decimal::new(-123_456, 5),
        Decimal::ONE,
        "почему",
        "USDT",
    );
    assert_eq!(
        text,
        "ранний выход подбора: лучшая прибыль по границам и сетке -1.2346 USDT ниже порога 1 с запасом \
         size.early_exit_margin_usd 0.5 — уточнение и финальная котировка не считались (почему)"
    );
}
