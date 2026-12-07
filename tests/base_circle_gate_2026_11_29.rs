//! Файл: tests/base_circle_gate_2026_11_29.rs
//! Что делает: круг Base, Gate — живые записи 29.11.2026 (tests/data/base_circle_2026-11-29): сеть Base у Gate
//! называется «BASEEVM» и в справочнике комиссий вывода (GET /wallet/withdraw_status, withdraw_fix_on_chains /
//! withdraw_percent_on_chains по USDC), и в адресах депозита (GET /wallet/deposit_address, multichain_addresses[].chain).
//! Адаптер Gate читает оба по одному имени сети: комиссия — withdraw_fix_on_chains[сеть] (venues/gate/networks_parse.rs
//! on_chain), адрес — multichain_addresses с chain == сеть (venues/gate/deposit_addr.rs fetch); сеть ядра — имя сети
//! справочника Gate. Значит, «BASEEVM» ядра совпадает с тем, что адаптер читает в обоих ответах.
//! Ограничение: ответа /spot/currencies (сети монеты с адресом контракта) в записях нет — разбор parse_networks целиком
//! на живой записи не сделан.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/data/base_circle_2026-11-29. Моков нет.
use serde_json::Value;

const NET: &str = "BASEEVM";

fn first_m(json: &str) -> Value {
    let all: Vec<Value> = serde_json::from_str(json).unwrap();
    all[0]["m"].clone()
}

#[test]
fn gate_base_network_is_baseevm_in_fees_and_deposit_addresses() {
    let fees = first_m(include_str!(
        "data/base_circle_2026-11-29/gate_withdraw_status_usdc.json"
    ));
    let usdc = fees
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["currency"] == "USDC")
        .expect("USDC в withdraw_status");
    assert_eq!(usdc["withdraw_fix_on_chains"][NET], "0.0500");
    assert_eq!(usdc["withdraw_percent_on_chains"][NET], "0%");
    let addr = first_m(include_str!(
        "data/base_circle_2026-11-29/gate_deposit_address_baseevm.json"
    ));
    let row = addr["multichain_addresses"]
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["chain"] == NET)
        .expect("адрес депозита в сети BASEEVM");
    assert_eq!(row["obtain_failed"], 0);
    assert!(
        row["address"]
            .as_str()
            .is_some_and(|a| a.starts_with("0x") && a.len() == 42)
    );
}
