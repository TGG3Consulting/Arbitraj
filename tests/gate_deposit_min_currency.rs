//! Файл: tests/gate_deposit_min_currency.rs
//! Что делает: решение 535 — минимум депозита Gate на валюту, не на сеть, на живой записи адреса депозита 29.11
//! (tests/data/base_circle_2026-11-29/gate_deposit_address_baseevm.json, GET /wallet/deposit_address): min_deposit_amount
//! — один, верхнего уровня (SDK gateapi-python docs/DepositAddress.md), у сетей multichain_addresses — только
//! min_confirms (docs/MultiChainAddressItem.md). Перенос сведений (deposit_min.rs apply) на монету с двумя сетями записи
//! справочника 04.11 (COOKIE: BSC и BASEEVM) ставит этот минимум обеим сетям, подтверждения — только сети запроса.
//! Кто вызывает: cargo test.
//! От чего зависит: venues/gate (deposit_min, networks_parse), core/types. Моков нет.

use std::collections::HashMap;
use std::str::FromStr;

use rust_decimal::Decimal;
use serde_json::Value;

use arb::core::types::{CoinNetworkInfo, VenueId};
use arb::venues::gate::deposit_min::apply;
use arb::venues::gate::networks_parse::{self, Extra};

const BSC: &str = "BSC";
const BASE: &str = "BASEEVM";

/// Справочник сетей формата ядра по записи 04.11 (все сети монет).
fn networks() -> Vec<CoinNetworkInfo> {
    let raw =
        std::fs::read_to_string("tests/data/cex_samples_2026_11_04/gate_spot_currencies.json")
            .expect("запись");
    let cur: Value = serde_json::from_str(&raw).expect("JSON");
    networks_parse::parse_networks(
        &cur,
        &Value::Array(vec![]),
        BSC,
        &VenueId("gate".into()),
        false,
        &HashMap::new(),
        &|_| Some(2),
    )
    .expect("разбор")
    .list
}

#[test]
fn minimum_is_per_currency_on_recording() {
    let raw = include_str!("data/base_circle_2026-11-29/gate_deposit_address_baseevm.json");
    let all: Vec<Value> = serde_json::from_str(raw).expect("JSON");
    let m = &all[0]["m"];
    let min = Decimal::from_str(m["min_deposit_amount"].as_str().expect("минимум валюты"))
        .expect("число");
    let items = m["multichain_addresses"].as_array().expect("сети");
    assert!(items.len() > 1);
    assert!(
        items.iter().all(|r| r.get("min_deposit_amount").is_none()),
        "минимума по сети в ответе нет"
    );
    let confirms = |chain: &str| {
        let r = items.iter().find(|r| r["chain"] == chain).expect("сеть");
        r["min_confirms"].as_u64().expect("min_confirms") as u32
    };
    assert_eq!((confirms(BSC), confirms(BASE)), (20, 5));
    // Перенос на монету с двумя сетями записи 04.11 (COOKIE: BSC и BASEEVM): запрос в сети BASEEVM.
    let mut list = networks();
    let e = Extra {
        deposit_min: Some(min),
        confirms: [(BASE.to_string(), confirms(BASE))].into(),
        ..Default::default()
    };
    apply(&mut list, "COOKIE", &e);
    let row = |net: &str| {
        list.iter()
            .find(|n| n.asset.ticker == "COOKIE" && n.network == net)
            .expect("сеть")
    };
    assert_eq!(row(BSC).deposit_min, Some(min));
    assert_eq!(row(BASE).deposit_min, Some(min));
    assert_eq!(row(BASE).deposit_confirmations, Some(5));
    assert_eq!(row(BSC).deposit_confirmations, None);
}
