//! CAT `20261203212420191CAT` recovery inputs at the gateway boundary.
//! The empty Funding payload and refusal text were observed. The Spot JSON is
//! a test reconstruction from the saved normalized balance, not a raw capture.

use std::time::Instant;

use arb::core::manual_rows::alert_record;
use arb::core::types::{ManualAction, StuckAlert, VenueId};
use arb::gateway::errors::ErrorCode;
use arb::notify::mirror_state::MirrorState;
use arb::notify::mirror_view::record_message;
use arb::venues::bingx::all_balances_parse::funding_balances;
use arb::venues::bingx::errors::{Op, from_code};
use rust_decimal::Decimal;
use serde_json::json;

const REFUSAL: &str = "You have a deposit that has not been completed. To ensure your funds are secure, withdrawals will only be allowed after the deposit is fully confirmed on the blockchain. Please try again later.";

#[test]
fn cat_funding_and_spot_inputs_do_not_invent_available_inventory() {
    let venue = VenueId("bingx".into());
    assert_eq!(
        from_code(100437, REFUSAL, Op::Withdraw, "").code,
        ErrorCode::WithdrawLocked
    );

    // The venue returned this empty Funding object. It says nothing about CAT ownership.
    let empty =
        serde_json::from_str(include_str!("data/bingx/cat_funding_empty_live.json")).unwrap();
    assert!(funding_balances(&venue, &empty).unwrap().is_empty());
    for unknown in [json!({}), json!({"assets": [{"unrecognized": "CAT"}]})] {
        assert!(funding_balances(&venue, &unknown).is_err());
    }

    let funding =
        serde_json::from_str(include_str!("data/bingx/cat_funding_data_2026-12-04.json")).unwrap();
    let funding_balances = funding_balances(&venue, &funding).unwrap();
    let cat = funding_balances
        .iter()
        .find(|row| row.asset == "CAT")
        .unwrap();
    let evaa = funding_balances
        .iter()
        .find(|row| row.asset == "EVAA")
        .unwrap();
    assert_eq!(cat.free, Decimal::new(788_027, 8));
    assert_eq!(evaa.free, Decimal::ZERO);
    assert_eq!(evaa.locked, Decimal::new(66_863_069_998, 8));

    // The Spot fixture records a later normalized reading, not the pre-buy balance.
    let spot: serde_json::Value =
        serde_json::from_str(include_str!("data/bingx/cat_spot_data_2026-12-04.json")).unwrap();
    let spot_free: Decimal = spot["balances"][0]["free"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(spot_free, Decimal::new(906_027, 8));
    let expected: Decimal = "10303207.648820000004".parse().unwrap();
    assert!(spot_free + cat.free < expected);
}

#[test]
fn unresolved_cat_card_offers_the_check_and_a_hand_sale() {
    let alert: StuckAlert = serde_json::from_value(json!({
        "id": "cat-recovery-test",
        "deal_id": "20261203212420191CAT",
        "venue": "bingx",
        "asset": {"ticker": "CAT", "bsc_contract": "0x6894cde390a3f51155ea41ed24a33a4827d3063d"},
        "qty": "10303207.648820000004",
        "at": "2026-12-03T21:24:45.704791023Z",
        "reason": REFUSAL,
        "balance_recovery": {"announced": true, "funding_move_started": false}
    }))
    .unwrap();
    let record = alert_record(&alert, Decimal::ZERO, "USDT");
    assert_eq!(record.buttons.len(), 2);
    // Решение 695: сверить снова и продолжить — или ввести сумму ручной продажи; других действий по этой карточке нет.
    let check = record.button("check_auto").unwrap();
    assert_eq!(check.title, "Сверить ещё раз и продолжить автоматически");
    let action = ManualAction::CheckWithdrawalBalance { alert_id: alert.id.clone() };
    assert_eq!(check.action, action);
    let sold = &record.buttons[1];
    assert_eq!(sold.title, "Продано вручную");
    assert!(matches!(&sold.action, ManualAction::SoldManually { deal_id, .. } if deal_id == &alert.deal_id));
    // Старая вкладка пришлёт прежнее поле auto — команда та же.
    let old = json!({"CheckWithdrawalBalance": {"alert_id": alert.id, "auto": false}});
    assert_eq!(serde_json::from_value::<ManualAction>(old).unwrap(), action);
    let (text, keyboard) = record_message(&record);
    assert!(!text.contains("100.00%"));
    assert!(keyboard.is_some());

    let mut mirror = MirrorState::default();
    assert!(mirror.apply(std::slice::from_ref(&record)).gone.is_empty());
    mirror.mark_sent(&record.key, text, 101, Instant::now());
    let diff = mirror.apply(&[]);
    assert_eq!(diff.gone.len(), 1);
    assert_eq!(diff.gone[0].1.msgs, vec![101]);
    assert!(mirror.apply(&[]).gone.is_empty());
}
