//! Файл: tests/universe_more_common/mod.rs
//! Что делает: общие помощники тестов этапа 2г DEX ↔ DEX (dexdex_universe_more*.rs): чтение записи (json / json.gz),
//! адрес и байты из поля записи.
//! Кто вызывает: tests/dexdex_universe_more.rs, tests/dexdex_universe_more2.rs.
//! От чего зависит: flate2, serde_json, alloy-primitives.
#![allow(dead_code)]

use std::io::Read;

use alloy_primitives::{Address, Bytes};
use serde_json::Value;

pub const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/first_run_dex_2026-11-26");

pub fn json(path: &str) -> Value {
    let mut s = String::new();
    let f = std::fs::File::open(path).expect(path);
    if path.ends_with(".gz") {
        flate2::read::GzDecoder::new(f).read_to_string(&mut s).expect("gzip");
    } else {
        std::io::BufReader::new(f).read_to_string(&mut s).expect("json");
    }
    serde_json::from_str(&s).expect("json")
}
pub fn addr(v: &Value) -> Address {
    v.as_str().expect("адрес").parse().expect("адрес")
}
pub fn bytes(v: &Value) -> Bytes {
    v.as_str().expect("байты").parse().expect("байты")
}

