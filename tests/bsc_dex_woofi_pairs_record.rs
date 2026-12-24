//! Файл: tests/bsc_dex_woofi_pairs_record.rs
//! Что проверяет: WooFi WooPPV2 на BSC, несколько пар одного контракта (решение 305, п. 1; T488-04), на записи публичного узла
//! tests/data/woofi/pairs.json (tools/public_record/pmm.py):
//! 1. ответы, по которым бот принимает пару (pools/verify_woo.rs), разбираются его ABI: quoteToken() = USDT, wooracle()
//!    ненулевой, слот EIP-1967 — реализация, у монеты есть цена state(); печатается, у каких монет цены нет;
//! 2. две пары подряд (WBNB → USDT, затем USDT → BTCB) в одной симуляции: первый обмен отдал ровно котировку, а котировка
//!    второй ноги после него та же, что до, и обмен отдал её же — независимые котировки ног одного контракта складываются.
//!    Сумма 20 000 USDT: вторая нога откатывается и до, и после первой (предел пула), первая нога её исход не меняет.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bsc_dex::pools::abi_woo. Моков нет.

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256, address, hex};
use serde_json::Value;

use arb::venues::bsc_dex::pools::abi_woo::{IWooPP, IWooracle};

const USDT: Address = address!("0x55d398326f99059fF775485246999027B3197955");

fn record() -> Value {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/woofi/pairs.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(v: &Value) -> Vec<u8> {
    hex::decode(v.as_str().expect("hex")).unwrap()
}

#[test]
fn pair_reads_follow_the_bot_abi() {
    let r = record();
    assert_eq!(IWooPP::quoteTokenCall::abi_decode_returns(&bytes(&r["quoteToken"])).unwrap(), USDT);
    assert_ne!(IWooPP::wooracleCall::abi_decode_returns(&bytes(&r["wooracle"])).unwrap(), Address::ZERO);
    assert!(!U256::from_be_slice(&bytes(&r["implementation_slot"])).is_zero(), "слот реализации пуст");
    let mut priced = 0;
    for (coin, s) in r["states"].as_object().unwrap() {
        let price = s.get("result").map(|h| IWooracle::stateCall::abi_decode_returns(&bytes(h)).expect("state").price);
        println!("{coin}: цена {price:?}");
        priced += usize::from(price.unwrap_or(0) > 0);
    }
    assert!(priced >= 3, "монет с ценой {priced}");
}

#[test]
fn second_pair_quote_does_not_depend_on_the_first() {
    let r = record();
    let mut full = 0;
    for t in r["twice"].as_array().unwrap() {
        let c = t["calls"].as_array().unwrap();
        let passed = |i: usize| c[i]["status"] == "0x1";
        let out = |i: usize| U256::from_be_slice(&bytes(&c[i]["returnData"]));
        assert!(passed(3), "{}: первый обмен откатился", t["usd"]);
        assert_eq!(out(3).to_string(), t["first_quote"].as_str().unwrap(), "{}: выход первой ноги", t["usd"]);
        assert_eq!(passed(0), passed(4), "{}: первая нога изменила исход второй", t["usd"]);
        assert_eq!(passed(4), passed(6), "{}: котировка и обмен второй ноги разошлись", t["usd"]);
        if passed(4) {
            assert_eq!((out(0), out(6)), (out(4), out(4)), "{}: котировка второй ноги", t["usd"]);
            full += 1;
        }
    }
    assert!(full > 0, "ни одной пары обменов целиком");
}
