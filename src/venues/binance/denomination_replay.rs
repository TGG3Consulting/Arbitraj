//! Проверка пропусков, смены контракта и отмены лота на строке Binance Wallet.
use super::*;
use crate::core::types::VenueId;
use crate::venues::binance::networks_parse::{DepositMin, parse_networks};

#[test]
fn verified_lot_survives_omission_only_for_the_same_listing() {
    let source = include_str!("../../../tests/data/binance_wallet_denomination/getall.json");
    let json: Value = serde_json::from_str(source).unwrap();
    let parse = |data: &Value| {
        parse_networks(
            data,
            "BSC",
            &VenueId("binance".into()),
            DepositMin::default(),
        )
        .unwrap()
    };
    let mut observed = parse(&json);
    let asset = observed.list[0].asset.clone();
    let mut facts = Vec::new();
    observed.units.reconcile(&mut facts);
    let persisted = serde_json::to_string(&facts).unwrap();
    let mut omitted = json.clone();
    omitted[0]["networkList"][0]
        .as_object_mut()
        .unwrap()
        .remove("denomination");
    let replay = |data: &Value| {
        let mut facts = serde_json::from_str(&persisted).unwrap();
        let mut next = parse(data);
        next.units.reconcile(&mut facts);
        next
    };
    assert_eq!(
        replay(&omitted).units.for_side(&asset, "BSC", true),
        Ok(Some(Decimal::new(1, 6)))
    );
    assert_eq!(
        parse(&omitted).units.for_side(&asset, "BSC", true),
        Ok(None)
    );
    let mut closed = omitted.clone();
    closed[0]["networkList"][0]["withdrawEnable"] = false.into();
    assert!(replay(&closed).units.for_side(&asset, "BSC", true).is_err());
    assert_eq!(
        replay(&closed).units.for_side(&asset, "BSC", false),
        Ok(Some(Decimal::new(1, 6)))
    );
    let mut changed = omitted.clone();
    changed[0]["networkList"][0]["contractAddress"] =
        "0x0000000000000000000000000000000000000001".into();
    let other = replay(&changed);
    assert!(other.units.for_side(&asset, "BSC", true).is_err());
    assert_eq!(
        other.units.for_side(&other.list[0].asset, "BSC", true),
        Ok(None)
    );
    omitted[0]["networkList"][0]["denomination"] = 1.into();
    assert_eq!(
        replay(&omitted).units.for_side(&asset, "BSC", true),
        Ok(None)
    );
}
