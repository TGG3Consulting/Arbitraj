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
        expires: Instant::now(),
    }
}

#[test]
fn final_sell_quote_updates_the_expected_profit_in_both_directions() {
    let original = budget(Gross::Sell { proceeds: Decimal::from(100) });
    let update = |expected| {
        final_budget(original, Side::Sell, Decimal::ONE, || panic!("sell input is not USDT"), Decimal::from(expected))
    };
    assert_eq!(update(98).unwrap().profit_usdt, Decimal::from(3));
    assert_eq!(update(98).unwrap().rate_capacity_usdt, original.rate_capacity_usdt);
    assert_eq!(update(101).unwrap().profit_usdt, Decimal::from(6));
    assert!(update(96).is_none());
}

#[test]
fn beldex_quantity_does_not_raise_the_original_router_minimum() {
    let original = budget(Gross::Buy { cost: Decimal::from(100), min_pct: Decimal::ZERO });
    let qty = Decimal::new(8732, 1);
    let paid = || Some(Decimal::from(102));
    let parent_block_output = Decimal::new(873066893614, 9);
    let mined_output = Decimal::new(873290434185, 9);
    assert!(final_budget(original, Side::Buy, qty, paid, parent_block_output).is_none());
    assert_eq!(final_budget(original, Side::Buy, qty, paid, mined_output).unwrap().profit_usdt, Decimal::from(3));
}
