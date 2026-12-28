//! Файл: core/buy_bound_money_tests.rs
//! Что проверяет: решение 591 — порог или пара не читаются — ордера нет; деньги границы: другие идущие покупки того же кошелька уменьшают только прибавку сверх
//! прежнего списания (others, spend_of), may_spend — по шагам сделки и времени покупки. Вторая сделка — тот же план BELDEX:
//! записи пересекающихся покупок нет (docs/TASKS.md, решение 591).
//! Кто вызывает: cargo test. От чего зависит: buy_bound_read.rs, buy_bound_read_tests.rs (ядро и план), ledger.rs. Моков нет.

use chrono::Duration;

use super::*;
use crate::core::types::{TradeRequest, TradeResult, TradeStatus};

#[tokio::test]
async fn an_unreadable_floor_or_pair_stops_the_order() {
    let core = start("stop").await;
    set(&core, MAX, dex(), Some("20")).await;
    let mut c = plan(&dir("bsc_dex", "bingx"));
    c.direction.asset.ticker = "НЕТ".into();
    assert!(order(&core, &deal(&c, "w1"), &c, CAP, None).is_err());
    let c = plan(&dir("bsc_dex", "bingx"));
    set(&core, "money.min_profit_usd", Scope::Global, None).await;
    let e = order(&core, &deal(&c, "w1"), &c, CAP, None).err().unwrap();
    assert!(e.contains("порог прибыли не читается"), "{e}");
}

#[tokio::test]
async fn purchases_of_the_same_wallet_reduce_only_the_extra_money() {
    let core = start("others").await;
    set(&core, MAX, dex(), Some("20")).await;
    let c = plan(&dir("bsc_dex", "bingx"));
    let free = Some(Decimal::from(120));
    let alone = order(&core, &deal(&c, "w1"), &c, CAP, free).unwrap();
    let open = |wallet: &str| {
        let plan = serde_json::to_value(&c).unwrap();
        let acc = Some(DexAccountId(wallet.into()));
        crate::core::ledger::open(&core, &c.direction, plan, c.profit_usd, acc)
    };
    // Своя сделка уже в учёте (как в executor.rs): шаг Buying, тот же кошелёк — свои деньги себе не вычитает.
    let mut own = open("w1");
    own.decided_at = Some(Utc::now());
    let worst = || order(&core, &own, &c, CAP, free).unwrap().worst.unwrap();
    let wide = worst();
    assert_eq!(
        Some(wide),
        alone.worst,
        "своя сделка не считается чужой покупкой"
    );
    open("w2");
    assert_eq!(worst(), wide, "другой кошелёк не мешает");
    // Свободно 120 − 57.18 × 1.2 меньше прежнего списания: остаётся прежнее (план × 1.005).
    let mut x = open("w1");
    let narrow = worst();
    assert!(narrow < wide && narrow >= c.buy_avg);
    assert!(narrow * c.qty <= c.spend_max && narrow * c.qty > c.spend_max * Decimal::new(9999, 4));
    // Куплено до нашего решения — баланс уже без этих денег.
    x.step = Step::Transfer;
    x.buy = Some(bought(&c, own.decided_at.unwrap() - Duration::seconds(1)));
    crate::core::ledger::save(&core, &x).await;
    assert_eq!(worst(), wide);
}

fn bought(c: &Calc, at: DateTime<Utc>) -> TradeResult {
    TradeResult {
        request: TradeRequest {
            venue: c.direction.buy_on.clone(),
            asset: c.direction.asset.clone(),
            side: Side::Buy,
            qty: c.qty,
            worst_price: crate::core::types::OwnPx::for_test(c.buy_worst),
            deal_id: "x".into(),
            route: None,
            exit_position: false,
            remeasure: None,
            cash: crate::core::types::Cash::Base,
            client_id: None,
        },
        status: TradeStatus::Filled,
        filled_qty: c.qty,
        avg_price: c.buy_avg,
        fees: vec![],
        venue_ref: "x".into(),
        chain: None,
        finished_at: at,
        executor: None,
    }
}

#[test]
fn a_purchase_may_spend_until_it_is_known_to_be_in_the_balance() {
    let c = plan(&dir("bsc_dex", "bingx"));
    let mut x = deal(&c, "w1");
    let now = Utc::now();
    for (step, want) in [
        (Step::Buying, true),
        (Step::Halted, true),
        (Step::Closed, false),
        (Step::WaitingHuman, false),
        (Step::TakenOver, false),
    ] {
        x.step = step;
        assert_eq!(may_spend(&x, Some(now)), want, "{step:?}");
    }
    x.step = Step::Transfer;
    for (shift, want) in [(-1, false), (0, true), (1, true)] {
        x.buy = Some(bought(&c, now + Duration::seconds(shift)));
        assert_eq!(may_spend(&x, Some(now)), want, "{shift}");
    }
    assert!(may_spend(&x, None));
}
