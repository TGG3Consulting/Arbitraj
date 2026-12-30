use super::{final_budget, Gross, ProfitBudget};
use crate::core::types::Side;
use rust_decimal::Decimal;
use std::time::Instant;

fn budget(gross: Gross) -> ProfitBudget {
    ProfitBudget {
        profit_usdt: Decimal::from(5),
        min_usdt: Decimal::ONE,
        planned_gross: Some(gross),
        native_usdt: Some(Decimal::from(600)),
        rate_capacity_usdt: Some(Decimal::from(3)),
        expires: Instant::now() + std::time::Duration::from_secs(60),
    }
}

#[test]
fn final_sell_quote_updates_the_expected_profit_in_both_directions() {
    let original = budget(Gross::Sell { proceeds: Decimal::from(100), rate: Decimal::ONE });
    let update = |expected| -> Option<ProfitBudget> {
        final_budget(original, Side::Sell, Decimal::ONE, || panic!("sell input is not USDT"), Decimal::from(expected), |_, _| None)?.ready_budget()
    };
    assert_eq!(update(98).unwrap().profit_usdt, Decimal::from(3));
    assert_eq!(update(98).unwrap().rate_capacity_usdt, original.rate_capacity_usdt);
    assert_eq!(update(101).unwrap().profit_usdt, Decimal::from(6));
    assert!(update(96).is_none());
}

/// Решение 770: продажа за R — выход в R переводится курсом один раз, а прибыль, порог и цена газа остаются в валюте сети: чаевые те же, что у продажи за неё.
#[test]
fn sale_for_another_currency_keeps_the_budget_in_the_network_currency() {
    let sold = |rate: Decimal, expected: Decimal| {
        let b = budget(Gross::Sell { proceeds: Decimal::from(100), rate: Decimal::ONE }).sold_at(rate);
        let b = final_budget(b, Side::Sell, Decimal::ONE, || panic!("sell input is not USDT"), expected, |_, _| None)?.ready_budget()?;
        Some((b.profit_usdt, b.min_usdt, b.native_usdt, b.rate_capacity_usdt))
    };
    for net in [98, 101] {
        let net = Decimal::from(net);
        let one = sold(Decimal::ONE, net).unwrap();
        for k in [Decimal::new(5, 1), Decimal::from(2)] {
            assert_eq!(sold(k, net / k), Some(one), "K {k}");
        }
    }
    assert!(sold(Decimal::new(5, 1), Decimal::from(192)).is_none());
}

#[test]
fn beldex_quantity_does_not_raise_the_original_router_minimum() {
    let original = budget(Gross::Buy { cost: Decimal::from(100), min_pct: Decimal::ZERO });
    let qty = Decimal::new(8732, 1);
    let paid = || Some(Decimal::from(102));
    let parent_block_output = Decimal::new(873066893614, 9);
    let mined_output = Decimal::new(873290434185, 9);
    assert!(final_budget(original, Side::Buy, qty, paid, parent_block_output, |_, _| None).is_none());
    assert_eq!(final_budget(original, Side::Buy, qty, paid, mined_output, |_, _| panic!("full quantity is already priced")).unwrap().ready_budget().unwrap().profit_usdt, Decimal::from(3));
}

#[test]
fn reduced_buy_uses_the_ready_net_and_never_waits_for_pricing() {
    let check = |economics, deadline| {
        let original = budget(Gross::Buy { cost: Decimal::from(100), min_pct: Decimal::ZERO });
        let (sender, receiver) = tokio::sync::oneshot::channel();
        if let Some(net) = economics { sender.send(Some((Decimal::from(net), deadline))).unwrap(); }
        let admission = final_budget(original, Side::Buy, Decimal::TEN, || Some(Decimal::from(100)),
            Decimal::from(9), |qty, paid| {
                assert_eq!((qty, paid), (Decimal::from(9), Decimal::from(100)));
                Some(receiver)
            }).unwrap();
        admission.ready_budget().map(|budget| budget.profit_usdt)
    };
    let fresh = Instant::now() + std::time::Duration::from_secs(10);
    assert_eq!(check(Some(3), Instant::now()), None);
    assert_eq!(check(Some(3), fresh), Some(Decimal::from(3)));
    assert_eq!(check(Some(8), fresh), Some(Decimal::from(5)));
    assert_eq!(check(Some(1), fresh), None);
    assert_eq!(check(None, fresh), None);
}