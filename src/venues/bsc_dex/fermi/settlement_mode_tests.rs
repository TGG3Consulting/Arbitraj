//! Тип маршрута в старых и новых карточках (в том числе старые записи денежного круга PropSettlementSlot — решение 539:
//! такие маршруты больше не строятся, но читаются) проверяется на параметрах Taurus Ethereum.
use super::*;
use alloy::primitives::B256;
use serde_json::Value;

fn fixture(bytes: &[u8]) -> Value {
    serde_json::from_reader(flate2::read::GzDecoder::new(bytes)).unwrap()
}

#[test]
fn changing_the_note_preserves_settlement_and_legacy_recovery_modes() {
    use crate::core::types::DexRoute;

    let taurus = fixture(include_bytes!(
        "../../../../tests/data/first_run_dex_2026-11-26/taurus_ethereum_bound_v2.json.gz"
    ));
    let cash = "0xdac17f958d2ee523a2206206994597c13d831ec7";
    let paid = taurus["builders"][0]["rows"].as_array().unwrap().iter()
        .find(|r| r["output"] == cash && r["withFrame"]["status"] == "paid").unwrap();
    let log = &paid["logs"][0];
    // В этом тесте хеш архивной симуляции служит непрозрачным идентификатором билета.
    let handle = serde_json::from_value::<B256>(log["transactionHash"].clone()).unwrap();
    let route = DexRoute {
        mode: RouteMode::PropSettlementSlot(Some(handle)),
        legs: vec![],
        block: u64::from_str_radix(log["blockNumber"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap(),
        gas_units: paid["withFrame"]["gas"].as_u64().unwrap(),
        executable: true,
        exec_note: None,
    };
    let old_note = "PropAMM: собственный однократный слот денежного шага";
    for (wire, mode, recover) in [
        (serde_json::json!({"PropSettlementSlot": handle}), RouteMode::PropSettlementSlot(Some(handle)), Some(handle)),
        (serde_json::json!({"PropSettlementSlot": null}), RouteMode::PropSettlementSlot(None), None),
        (serde_json::json!({"Slot": handle}), RouteMode::Slot(handle), Some(handle)),
        (serde_json::json!("SlotIndicative"), RouteMode::SlotIndicative, None),
        (serde_json::json!("Direct"), RouteMode::Direct, None),
    ] {
        for note in [None, Some(old_note), Some("Изменённое пояснение")] {
            let mut stored = serde_json::to_value(&route).unwrap();
            stored["mode"] = wire.clone();
            stored["exec_note"] = serde_json::json!(note);
            let r: DexRoute = serde_json::from_value(stored).unwrap();
            assert_eq!(r.mode, mode);
            assert_eq!(serde_json::to_value(r.mode).unwrap(), wire);
            assert_eq!(r.mode.slot_ticket(), recover);
        }
    }
}
