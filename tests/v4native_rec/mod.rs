//! Файл: tests/v4native_rec/mod.rs
//! Что делает: решения 584, 617 — чтение записей клеток Universal Router (tests/data/v4_native_ur_*): значения JSON и запись
//! реестра бота по пулу записи (ключ — слова calldata, обёртка — tokens[0]).
//! Кто вызывает: tests/v4native_584_ur_record.rs, tests/v4native_617_glue.rs.
//! От чего зависит: pools/{families, key, registry}.rs.
#![allow(dead_code)]

use alloy_primitives::aliases::I24;
use alloy_primitives::{Address, B256, U256};
use serde_json::Value;

use arb::core::types::{PoolKind, PoolRef};
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::key::{InfinityPoolKeyData, PoolKey, UniswapPoolKeyData};
use arb::venues::bsc_dex::pools::registry::Entry;

pub fn json(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("файл записи")).expect("JSON")
}

pub fn txt(v: &Value) -> &str {
    v.as_str().expect("строка")
}

pub fn num(v: &Value) -> U256 {
    U256::from_str_radix(txt(v), 10).expect("число")
}

pub fn adr(v: &Value) -> Address {
    txt(v).parse().expect("адрес")
}

/// Запись реестра по пулу записи (ключ — слова calldata, обёртка — tokens[0]).
pub fn entry(base: &Entry, p: &Value) -> Entry {
    let data = alloy_primitives::hex::decode(txt(&p["data"])).unwrap();
    let w = |i: usize| U256::from_be_slice(&data[32 * i..32 * (i + 1)]);
    let a = |i: usize| Address::from_word(B256::from(w(i)));
    let fam = txt(&p["fam"]);
    let mut e = base.clone();
    let (kind, key) = match fam {
        "v4" => ("uniswap_v4", PoolKey::Uniswap(UniswapPoolKeyData {
            currency0: a(0),
            currency1: a(1),
            fee: w(2).to(),
            tick_spacing: I24::try_from(w(3).to::<i32>()).unwrap(),
            hooks: a(4),
        })),
        _ => (if fam == "infinity_bin" { "pancakeswap_infinity_bin" } else { "pancakeswap_infinity_cl" },
            PoolKey::Infinity(InfinityPoolKeyData {
                currency0: a(0),
                currency1: a(1),
                hooks: a(2),
                manager: a(3),
                fee: w(4).to(),
                parameters: B256::from(w(5)),
            })),
    };
    e.family = families::make("x-584-rec", kind).unwrap();
    assert_eq!(key.id().to_string(), txt(&p["pool_id"]), "ключ записи → PoolId");
    e.pool.kind = if fam == "infinity_bin" { PoolKind::Bin } else { PoolKind::Cl };
    e.pool.reference = PoolRef::Singleton { manager: adr(&p["pool_manager"]), id: key.id() };
    (e.pool.token0, e.pool.token1) = (adr(&p["tokens"][0]), adr(&p["tokens"][1]));
    e.key = Some(key);
    e
}
