//! Файл: tests/qpause_581_fluid_center.rs
//! Что делает: решение 581, этап 2 (Fluid DEX Lite, внешняя цена центра) на записи Ethereum (tests/data/qpause_581_fluid/
//! fluid_deployer_26665357.json.gz, публичный узел, только чтение — README.md папки):
//! - DEPLOYER_CONTRACT из кода ядра 0xBbcb…6e00 = args[2] развёртывания (deployments/mainnet/FluidDexLite.json);
//!   код с одним изменённым байтом (иная сборка) → None;
//! - AddressCalcs(DEPLOYER, nonce) для nonce 1, 2, 127, 128, 255, 256, 300 (все ветки RLP) = адреса записи, у каждого на
//!   блоке есть код (контракты, развёрнутые DEPLOYER — значит, формула = адрес CREATE); nonce 0 → None.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::pools::fluid_lite_center, flate2, sha2.

use alloy_primitives::{Address, U256};
use serde_json::Value;
use sha2::{Digest, Sha256};

use arb::venues::bsc_dex::pools::fluid_lite_center::{address_calc, deployer, nonce};

const DIR: &str = "tests/data/qpause_581_fluid";
const FILE: &str = "fluid_deployer_26665357.json.gz";

/// Запись, сверенная с sha256.txt. Ошибок нет (тест падает).
fn record() -> Value {
    let b = std::fs::read(format!("{DIR}/{FILE}")).unwrap();
    let sums = std::fs::read_to_string(format!("{DIR}/sha256.txt")).unwrap();
    let want = sums.lines().find(|l| l.ends_with(FILE)).unwrap().split_whitespace().next().unwrap();
    assert_eq!(hex::encode(Sha256::digest(&b)), want);
    serde_json::from_reader(flate2::read::GzDecoder::new(&b[..])).unwrap()
}

#[test]
fn deployer_from_core_code() {
    let d = record();
    let code = hex::decode(d["code"].as_str().unwrap().trim_start_matches("0x")).unwrap();
    let want: Address = "0x4EC7b668BAF70d4A4b0FC7941a7708A07b6d45Be".parse().unwrap();
    assert_eq!(deployer(&code), Some(want));
    let mut other = code.clone();
    other[100] ^= 1;
    assert_eq!(deployer(&other), None);
    assert_eq!(deployer(&code[..9000]), None);
}

#[test]
fn address_calc_is_create_address() {
    let d = record();
    let dep: Address = "0x4EC7b668BAF70d4A4b0FC7941a7708A07b6d45Be".parse().unwrap();
    let all = d["nonces"].as_array().unwrap();
    assert_eq!(all.len(), 7);
    for n in all {
        let want: Address = n["address"].as_str().unwrap().parse().unwrap();
        assert_eq!(address_calc(dep, n["nonce"].as_u64().unwrap() as u32), Some(want));
        assert!(n["codeBytes"].as_u64().unwrap() > 0, "{n}");
    }
    assert_eq!(address_calc(dep, 0), None);
    assert_eq!(nonce(U256::from(300u32) << 63), 300);
}
