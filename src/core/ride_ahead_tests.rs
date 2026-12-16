//! Файл: core/ride_ahead_tests.rs
//! Что делает: решение 561, Р8 — объём «впереди» докупки в единицах B на записи SNDKB 24.11.2026
//! (tests/data/bsc_units_2026_11_24: сделка poloniex → bsc_dex, куплено 3,240427 биржевых единиц; единицы 8 биржевых
//! на сетевой токен — те же, что в prices_unit_tests.rs по записи плана 20261124142525658SNDKB).
//! Кто вызывает: cargo test. От чего зависит: core/ride_ahead.rs.

use super::*;
use serde_json::json;

fn recorded() -> (Direction, Decimal) {
    let row: Value = serde_json::from_str(include_str!(
        "../../tests/data/bsc_units_2026_11_24/deal_entry.json"
    ))
    .unwrap();
    let d: Direction = serde_json::from_value(row["direction"].clone()).unwrap();
    let qty: Decimal = serde_json::from_value(row["buy"]["filled_qty"].clone()).unwrap();
    (d, qty)
}

fn shares() -> UnitRatio {
    UnitRatio {
        buy_per_raw: Decimal::from(8u32),
        sell_per_raw: Decimal::ONE,
        raw_decimals: Some(18),
    }
}

#[test]
fn deal_on_a_counts_in_units_of_b_by_its_plan() {
    let (d, qty) = recorded();
    let plan = json!({ "units_b_per_a": shares() });
    // 3,240427 биржевых единиц Poloniex = 3,240427 / 8 сетевых токенов на bsc_dex, а не 3,240427.
    let ahead = on_sell(&d, &d.buy_on, qty, &plan).unwrap();
    assert_eq!(ahead, qty / Decimal::from(8u32));
    assert_ne!(ahead, qty);
}

#[test]
fn identity_plan_and_deal_on_b_keep_old_numbers() {
    let (d, qty) = recorded();
    // План без поля (тождество не пишется), пустой и Null — числа прежние.
    for plan in [json!({}), Value::Null, json!({ "qty": "1" })] {
        assert_eq!(on_sell(&d, &d.buy_on, qty, &plan).unwrap(), qty);
    }
    // Монета уже на B — её qty в единицах B как есть.
    let plan = json!({ "units_b_per_a": shares() });
    assert_eq!(on_sell(&d, &d.sell_on, qty, &plan).unwrap(), qty);
}

#[test]
fn third_venue_is_zero_and_broken_plan_refuses() {
    let (d, qty) = recorded();
    // После перегона монета на третьей площадке — на bsc_dex она не продастся: впереди 0, не отказ.
    let other = VenueId("gate".into());
    assert_eq!(on_sell(&d, &other, qty, &json!({ "units_b_per_a": shares() })).unwrap(), Decimal::ZERO);
    let broken = json!({ "units_b_per_a": "не единицы" });
    assert!(on_sell(&d, &d.buy_on, qty, &broken).is_err());
}
