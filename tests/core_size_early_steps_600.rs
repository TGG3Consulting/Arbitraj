//! Файл: tests/core_size_early_steps_600.rs
//! Что проверяет: решение 600 — size.early_check_steps (Extra.check_steps) перед ранним выходом 337:
//! - цикл DEX ↔ DEX на записанных пулах (tests/cycle_common; сценарий: ликвидность ÷ 1, 100, 1000, затраты 1 USDT, бюджет
//!   50 000, порог — лучшая прибыль полного подбора, запас 0,5): посчитанные точки ниже пола, а проходящий вход есть —
//!   без K сделка теряется, с K = 8 находится, и прибыль не хуже полного подбора (на плоской вершине — до 0,01: остановка
//!   уточнения). Точки деления границ пополам (их не
//!   было в модели t159) спасают часть циклов и без K;
//! - биржевые направления на записи CAKE (tests/size_common) — та же функция: с K выход не чаще, чем без него;
//!   безнадёжный кандидат выходит и с K;
//! - задана одна size.early_check_steps (пола нет) — точки, итог и сводка прежние.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{size_search, size_early}, tests/cycle_common, tests/size_common.

mod cycle_common;
mod route_common;
mod size_common;

use arb::core::size::{Found, Params};
use arb::core::size_search::search;
use arb::venues::bsc_dex::quote::flash_book::Fee;
use cycle_common::{RecCycle, Scene};
use rust_decimal::Decimal;
use size_common::Rec;
use size_common::curve::{Dir, RecCurve};

/// Совет FIRST_RUN.
const K: u32 = 8;

fn with(mut p: Params, floor: Option<Decimal>, steps: Option<u32>) -> Params {
    p.early_floor = floor;
    p.ext.check_steps = steps;
    p
}

fn json<T>(f: &Found<T>) -> String {
    format!("{} {}", serde_json::to_string(&f.choice).unwrap(), f.early)
}

#[tokio::test]
async fn cycle_peak_between_grid_points_is_not_lost() {
    let s = Scene::load().await;
    let (mut lost, mut passing) = (0, 0);
    for k in [1, 100, 1000] {
        for (name, legs) in s.cycles(k) {
            let mut c = RecCycle {
                ctx: s.ctx(),
                legs: &legs,
                cost: Decimal::ONE,
                fee: Fee::Zero,
                loan_in_goal: true,
                evals: 0,
            };
            let base = cycle_common::params(Decimal::from(50_000));
            let full = search(&mut c, &base).await.expect("подбор");
            let only = search(&mut c, &with(base.clone(), None, Some(K))).await;
            assert_eq!(
                json(&only.unwrap()),
                json(&full),
                "{name}: одна K меняет подбор"
            );
            // Порог проходит только лучший вход; пол — порог минус запас 0,5.
            let floor = full.best.profit - Decimal::new(5, 1);
            if full.best.profit <= Decimal::ZERO {
                continue;
            }
            passing += 1;
            let old = search(&mut c, &with(base.clone(), Some(floor), None)).await;
            lost += usize::from(old.unwrap().early);
            let new = search(&mut c, &with(base, Some(floor), Some(K)))
                .await
                .unwrap();
            println!("{name} ÷{k}: {} → {}", full.best.profit, new.best.profit);
            assert!(!new.early, "{name} ÷{k}: проходящий цикл потерян с K = {K}");
            assert!(
                new.best.profit >= full.best.profit - Decimal::new(1, 2),
                "{name} ÷{k}: хуже полного подбора"
            );
        }
    }
    assert!(passing >= 6, "проходящих мало: {passing}");
    assert!(
        lost > 0,
        "337 без K ничего не теряет — проверка пуста: {lost}"
    );
}

#[tokio::test]
async fn venues_use_the_same_check() {
    let rec = Rec::load("early-steps-600").await;
    for dir in [Dir::DexToBingx, Dir::BingxToDex] {
        for budget in [20u32, 200, 1000] {
            let base = size_common::params(&rec, dir, budget.into());
            let mut c = RecCurve {
                rec: &rec,
                dir,
                slip: Decimal::ONE,
            };
            let Ok(full) = search(&mut c, &base).await else {
                continue;
            };
            let only = search(&mut c, &with(base.clone(), None, Some(K))).await;
            assert_eq!(
                json(&only.unwrap()),
                json(&full),
                "{dir:?} {budget}: одна K"
            );
            let best = full.best.profit;
            for gap in [Decimal::new(1, 6), Decimal::new(1, 3), Decimal::new(1, 1)] {
                let floor = Some(best - gap);
                let old = search(&mut c, &with(base.clone(), floor, None))
                    .await
                    .unwrap();
                let new = search(&mut c, &with(base.clone(), floor, Some(K)))
                    .await
                    .unwrap();
                assert!(old.early || !new.early, "{dir:?} {budget}: с K выход чаще");
                assert!(
                    new.early || new.best.profit >= best - gap,
                    "{dir:?} {budget}"
                );
            }
            let high = with(base, Some(best + Decimal::ONE), Some(K));
            let none = search(&mut c, &high).await.unwrap();
            assert!(none.early, "{dir:?} {budget}: безнадёжный обязан выйти");
            assert!(
                none.choice.evals < high.max_evals,
                "{dir:?} {budget}: предел расчётов"
            );
        }
    }
}
