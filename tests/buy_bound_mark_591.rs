//! Файл: tests/buy_bound_mark_591.rs
//! Что делает: решение 591 — признак покупки (gateway/buy_bound.rs) на записи BELDEX 03.12.2026: чаевые без признака
//! прежние, с признаком — по прибыли на минимуме выхода; признак действует только для своего ордера; сборка KyberSwap обязана
//! гарантировать минимум; сторож места признака в core/executor.rs. Затраты в монете (K) подставлены: записи с ними нет.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::gateway::{buy_bound, tip_budget}, src/core/executor.rs (текст). Моков нет.

mod buy_bound_common;

use std::time::Instant;

use rust_decimal::Decimal;

use arb::core::types::Side;
use arb::gateway::buy_bound::{after_buy, covers, of, plan_price, scope, set_min};
use arb::gateway::tip_budget::{Gross, ProfitBudget};

use buy_bound_common::{beldex, bounded, d, dec, mark, req};

fn budget(cost: Decimal) -> ProfitBudget {
    ProfitBudget {
        profit_usdt: d("0.8783349245608470903889956755"),
        min_usdt: d("0.05"),
        planned_gross: Some(Gross::Buy {
            cost,
            min_pct: d("0.01"),
        }),
        native_usdt: None,
        rate_capacity_usdt: None,
        expires: Instant::now(),
    }
}

#[tokio::test]
async fn tips_without_the_mark_are_unchanged() {
    let cost = dec(&beldex()["invested"]);
    let paid = cost * d("1.01");
    let check = || {
        let b = budget(cost).after_buy(paid).unwrap();
        assert_eq!(b.profit_usdt, budget(cost).profit_usdt - (paid - cost));
        assert_eq!(b.min_usdt, d("0.05"));
    };
    check();
    scope(None, async { check() }).await;
}

#[tokio::test]
async fn tips_with_the_mark_use_the_profit_at_the_minimum() {
    let m = bounded();
    let cost = dec(&beldex()["invested"]);
    let paid = cost * d("1.01");
    scope(mark(&m), async {
        assert!(
            budget(cost).after_buy(paid).is_none(),
            "минимум не записан — чаевых нет"
        );
        let r = req(Side::Buy, &m);
        set_min(&r, Some(m.q_min(paid).unwrap()));
        let b = budget(cost).after_buy(paid).unwrap();
        assert_eq!(b.profit_usdt, m.profit_at(d("869.5"), paid).unwrap());
        assert!(b.profit_usdt >= b.min_usdt && b.profit_usdt < d("0.06"));
        set_min(&r, Some(m.qty));
        assert_eq!(after_buy(d("0.01"), Decimal::ZERO, cost), Some(d("0.01")));
        set_min(&r, None);
        assert!(budget(cost).after_buy(paid).is_none());
    })
    .await;
    // Множитель (q + K) / q: K подставлен.
    let m = arb::gateway::buy_bound::Model { coin: m.qty, ..m };
    scope(mark(&m), async {
        set_min(&req(Side::Buy, &m), Some(m.qty));
        assert_eq!(after_buy(d("-100"), Decimal::ONE, cost), Some(d("-102")));
    })
    .await;
}

#[tokio::test]
async fn the_mark_belongs_to_one_order_only() {
    let m = bounded();
    assert!(of(&req(Side::Buy, &m)).is_none());
    scope(mark(&m), async {
        let own = req(Side::Buy, &m);
        assert_eq!(plan_price(&own), Some(m.avg));
        let mut other = [own.clone(), own.clone(), own.clone(), own];
        other[0].side = Side::Sell;
        other[1].deal_id = "другая".into();
        other[2].qty += Decimal::ONE;
        other[3].asset.contract = None;
        assert!(other.iter().all(|r| of(r).is_none()));
    })
    .await;
}

#[tokio::test]
async fn an_outer_build_must_guarantee_the_minimum() {
    let m = bounded();
    let paid = m.qty * m.avg;
    let r = req(Side::Buy, &m);
    assert!(
        covers(&r, (Decimal::ONE, paid), 50).is_ok(),
        "признака нет — не проверяется"
    );
    scope(mark(&m), async {
        // По плану минимум 861.3 (из записи), граница цены — 860.73.
        assert!(covers(&r, (m.qty, paid), 50).is_ok());
        assert!(covers(&r, (m.qty, paid), 200).is_err());
    })
    .await;
}

/// Признак действует там же, где бюджет чаевых, а будущее ордера — в куче (стек сделки).
#[test]
fn the_mark_wraps_the_same_future_as_the_tip_budget() {
    let code = include_str!("../src/core/executor.rs");
    let mark = "let trade = crate::gateway::buy_bound::scope(bound.mark, Box::pin(trade));";
    let tips = "let trade = crate::gateway::tip_budget::scope(bound.tips, trade);";
    let at = code.find(mark).expect("признак границы у покупки");
    assert!(code[at + mark.len()..].trim_start().starts_with(tips));
    assert!(!include_str!("../src/core/buy_bound_read.rs").contains(".await"));
}
