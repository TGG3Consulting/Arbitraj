//! Файл: tests/core_cycle_loan_599.rs
//! Что проверяет: решение 599 — подбор входа цикла DEX ↔ DEX считает ту же прибыль, что порог плана: (чистая − комиссия
//! займа) × курс базы (cycle_plan_flash.rs profit, одна функция). На записанных пулах (tests/cycle_common):
//! - режим займа: прибыль плана на найденном входе не хуже, чем при прежней цели (без комиссии), и бывает лучше;
//! - режим кошелька (комиссия 0): каждая посчитанная точка, найденный вход и сводка — те же до знака.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{cycle_curve, cycle_plan_flash, size_search}, tests/cycle_common.

mod cycle_common;
mod route_common;
mod size_common;

use arb::core::cycle_plan_flash::profit;
use arb::core::size::Found;
use arb::core::size_search::search;
use arb::core::types::CycleQuote;
use arb::venues::bsc_dex::quote::flash_book::Fee;
use arb::venues::bsc_dex::quote::route_calc::Leg;
use cycle_common::{RecCycle, Scene, params};
use rust_decimal::Decimal;

/// Подбор входа. Принимает: сцену, ноги, комиссию займа, бюджет, цель с комиссией.
async fn run(s: &Scene, legs: &[Leg], fee: Fee, budget: u32, goal: bool) -> Found<CycleQuote> {
    let mut c = RecCycle {
        ctx: s.ctx(),
        legs,
        cost: Decimal::new(5, 2),
        fee,
        loan_in_goal: goal,
        evals: 0,
    };
    search(&mut c, &params(budget.into()))
        .await
        .expect("подбор")
}

#[tokio::test]
async fn loan_fee_is_in_the_goal() {
    let s = Scene::load().await;
    let (mut most, mut moved) = (Decimal::ZERO, 0);
    for k in [1, 100] {
        for (name, legs) in s.cycles(k) {
            for bps in [5, 30] {
                let old = run(&s, &legs, Fee::Bps(bps), 50_000, false).await;
                let new = run(&s, &legs, Fee::Bps(bps), 50_000, true).await;
                assert_eq!(
                    new.best.profit,
                    profit(&new.best.data),
                    "цель = прибыль плана"
                );
                let gain = profit(&new.best.data) - profit(&old.best.data);
                println!(
                    "{name} ÷{k} {bps} бп: вход {} → {}, +{gain}",
                    old.best.qty, new.best.qty
                );
                // Допуск — ширина остановки уточнения size.tolerance_pct (вершина плоская).
                assert!(
                    gain > -Decimal::new(1, 2),
                    "{name}: с комиссией в цели хуже на {gain}"
                );
                assert!(
                    new.best.qty <= old.best.qty + Decimal::TEN,
                    "{name}: вход вырос"
                );
                most = most.max(gain);
                moved += usize::from(new.best.qty < old.best.qty);
            }
        }
    }
    assert!(
        moved > 0,
        "комиссия ни разу не сдвинула вход — проверка пуста"
    );
    assert!(
        most > Decimal::ONE,
        "наибольший выигрыш {most} — в модели t159 больше 4"
    );
}

#[tokio::test]
async fn wallet_mode_is_the_same_to_the_digit() {
    let s = Scene::load().await;
    for k in [1, 1000] {
        for (name, legs) in s.cycles(k) {
            let old = run(&s, &legs, Fee::Zero, 5_000, false).await;
            let new = run(&s, &legs, Fee::Zero, 5_000, true).await;
            assert_eq!(
                new.best.profit.to_string(),
                old.best.profit.to_string(),
                "{name}"
            );
            assert_eq!(new.best.data, old.best.data, "{name}");
            let json = |f: &Found<CycleQuote>| serde_json::to_string(&f.choice).unwrap();
            assert_eq!(json(&new), json(&old), "{name}");
        }
    }
}
