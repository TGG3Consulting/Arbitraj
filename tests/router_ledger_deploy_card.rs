//! Файл: tests/router_ledger_deploy_card.rs
//! Что делает: решение 580 — сверяет карточку размещения RouterLedgerAdapter в Ethereum
//! (ui/src/assets/router-ledger-ethereum.json — «Разместить RouterLedgerAdapter в Ethereum» в карточке DEX) с профилем
//! sashimiswap (config/first_run_dex.json) и записью реестра SashimiSwap (фабрика, Router02, код Router02, хранилище):
//! те же адреса, runtime карточки ∈ dex.module_runtime_hashes, аргументы конструктора — фабрика, Router02, хранилище,
//! хеш кода Router02; SHA-256 кода создания совпадает. Совпадение карточки со сборкой solc проверяет работа CI
//! router-ledger-card (scripts/router_ledger_manifest.py + diff).
//! Кто вызывает: cargo test.
//! От чего зависит: записанные файлы выше, sha2, flate2, alloy-primitives.

use serde_json::Value;
use sha2::{Digest, Sha256};

#[test]
fn router_ledger_card_matches_profile_and_registry_record() {
    let card: Value = serde_json::from_str(include_str!("../ui/src/assets/router-ledger-ethereum.json")).unwrap();
    let record: Value = serde_json::from_reader(flate2::read::GzDecoder::new(
        &include_bytes!("data/first_run_dex_2026-11-26/sashimi_ethereum_registry.json.gz")[..],
    ))
    .unwrap();
    let rows: Vec<Value> = serde_json::from_str(include_str!("../config/first_run_dex.json")).unwrap();
    let profile = &rows.iter().find(|r| r["id"] == "sashimiswap" && r["chain_id"] == 1).unwrap()["settings"];

    assert_eq!((card["kind"].as_str(), card["chainId"].as_u64()), (Some("v2_router_ledger_v5"), Some(1)));
    assert_eq!(profile["dex.kind"], "v2_router_ledger");
    assert_eq!(card["factory"], profile["dex.factory"]);
    assert_eq!(card["factory"], record["factory"]);
    assert_eq!(card["router"], profile["dex.router"]);
    assert_eq!(card["router"], record["origin"]["router"]);
    assert_eq!(card["routerHash"], profile["dex.router_runtime_hash"]);
    assert_eq!(card["routerHash"], record["origin"]["router_runtime"]);
    assert_eq!(card["vault"], record["vault"]);
    assert_eq!(card["sourceBlock"], record["selector"]["blockHash"]);
    assert!(profile["dex.module_runtime_hashes"].as_array().unwrap().contains(&card["runtimeKeccak"]));

    let word = |v: &Value| format!("{:0>64}", &v.as_str().unwrap()[2..]);
    let data = card["data"].as_str().unwrap();
    let args = [&card["factory"], &card["router"], &card["vault"], &card["routerHash"]].map(word).concat();
    assert!(data.ends_with(&args));
    let bytes = alloy_primitives::hex::decode(&data[2..]).unwrap();
    assert_eq!(alloy_primitives::hex::encode(Sha256::digest(&bytes)), card["creationSha256"].as_str().unwrap());
}
