//! Файл: tests/v4native_584_codes.rs
//! Что проверяет: решение 584 (критик реализации, В2) — коды в сети менеджеров и Universal Router (tests/data/
//! v4native_codes_2026-12-23, eth_getCode на голове публичных узлов): keccak256 каждого файла = записи codes.json, а у BSC —
//! записи своего узла v4native_bsc_2026-12-19 (code35.json — менеджеры и Vault, ur.json — роутеры); у Ethereum, Arbitrum и Base — codeHash
//! eth_getProof той же выгрузки (PoolManager — 0x785f1014…1293 ответа сервера). На этих кодах идёт evmtest v7
//! (contracts/evmtest/v4native.mjs).
//! От чего зависит: только записи.

use alloy_primitives::{B256, keccak256};
use serde_json::Value;

const DIR: &str = "tests/data/v4native_codes_2026-12-23";
const OWN: &str = "tests/data/v4native_bsc_2026-12-19";

fn json(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("файл записи")).expect("JSON")
}

/// keccak256 кода файла (hex без 0x) и его длина. Ошибок нет: битый файл — паника теста.
fn code(path: &str) -> (B256, usize) {
    let hex = std::fs::read_to_string(path).expect("файл кода");
    let b = alloy_primitives::hex::decode(hex.trim()).expect("hex");
    (keccak256(&b), b.len())
}

fn hash(v: &Value) -> B256 {
    v.as_str().expect("строка хеша").parse().expect("хеш")
}

#[test]
fn net_codes_match_records() {
    for net in ["bsc", "ethereum", "bsc_permit2", "ethereum_permit2", "arbitrum", "base", "base_infinity"] {
        let rec = json(&format!("{DIR}/{net}/codes.json"));
        let all = rec["коды"].as_object().unwrap();
        assert!(!all.is_empty());
        for (name, c) in all {
            let (k, len) = code(&format!("{DIR}/{net}/{}", c["файл"].as_str().unwrap()));
            assert_eq!(k, hash(&c["keccak256_кода"]), "{net} {name}: keccak файла = запись");
            assert_eq!(len as u64, c["длина_байт"].as_u64().unwrap(), "{net} {name}: длина");
            if net.starts_with("ethereum") || ["arbitrum", "base", "base_infinity"].contains(&net) {
                assert_eq!(k, hash(&c["codeHash_getProof"]), "{net} {name}: keccak = codeHash eth_getProof");
            }
        }
    }
    let bsc = json(&format!("{DIR}/bsc/codes.json"));
    let own = json(&format!("{OWN}/code35.json"));
    for (name, own_name) in [
        ("pm_uniswap_v4", "poolmanager_uniswap_v4_bsc"),
        ("vault_infinity", "vault_infinity"),
        ("clpoolmanager", "clpoolmanager"),
        ("binpoolmanager", "binpoolmanager"),
    ] {
        let (a, b) = (&bsc["коды"][name], &own["коды"][own_name]);
        assert_eq!(hash(&a["keccak256_кода"]), hash(&b["codeHash_getProof"]), "{name}: = codeHash своего узла");
        assert_eq!(a["адрес"].as_str().unwrap().to_lowercase(), b["адрес"].as_str().unwrap().to_lowercase());
    }
    let ur = json(&format!("{OWN}/ur.json"));
    for (name, dex) in [("ur_uniswap", "uniswap-v4-bsc"), ("ur_pancake_infinity", "pancakeswap-infinity-clmm")] {
        let b = &ur["DEX"][dex]["dex.universal_router"];
        assert_eq!(hash(&bsc["коды"][name]["keccak256_кода"]), hash(&b["codeHash_getProof"]), "{name}: = codeHash своего узла");
    }
    let p2 = json(&format!("{DIR}/bsc_permit2/codes.json"));
    for (name, dex) in [("permit2", "uniswap-v4-bsc"), ("permit2_pancake", "pancakeswap-infinity-clmm")] {
        let b = &ur["DEX"][dex]["dex.permit2"];
        assert_eq!(hash(&p2["коды"][name]["keccak256_кода"]), hash(&b["codeHash_getProof"]), "{name}: = codeHash своего узла");
    }
    let eth = json(&format!("{DIR}/ethereum/codes.json"));
    let pm = hash(&eth["коды"]["pm_uniswap_v4"]["keccak256_кода"]);
    assert!(format!("{pm:#x}").starts_with("0x785f1014") && format!("{pm:#x}").ends_with("1293"), "PoolManager Ethereum — ответ сервера");
}
