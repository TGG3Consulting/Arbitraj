//! Файл: tests/memebox_deploy_card.rs
//! Что делает: сверяет карточку размещения MemeboxAdapter на Base (ui/src/assets/memebox-base.json — кнопка
//! «Разместить MemeboxAdapter на Base» в карточке DEX) с профилем memebox-base (config/first_run_dex.json) и с принятой
//! записью исполнения модуля (tests/data/first_run_dex_2026-11-26/memebox_base_module.json): та же фабрика, тот же
//! runtime, аргумент конструктора — адрес фабрики, SHA-256 кода создания совпадает. Совпадение карточки со сборкой
//! solc проверяет работа CI memebox-card (scripts/memebox_deployment_manifest.py + diff).
//! Кто вызывает: cargo test.
//! От чего зависит: записанные файлы выше, sha2, alloy-primitives.

use serde_json::Value;
use sha2::{Digest, Sha256};

fn read(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

#[test]
fn memebox_base_card_matches_profile_and_accepted_record() {
    let card = read(include_str!("../ui/src/assets/memebox-base.json"));
    let record = read(include_str!(
        "data/first_run_dex_2026-11-26/memebox_base_module.json"
    ));
    let profiles = read(include_str!("../config/first_run_dex.json"));
    let profile = &profiles
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "memebox-base" && r["chain_id"] == 8453)
        .unwrap()["settings"];

    assert_eq!(card["kind"], "memebox_v5");
    assert_eq!(card["chainId"], 8453);
    assert_eq!(record["chain"], 8453);
    assert_eq!(card["factory"], profile["dex.factory"]);
    assert_eq!(card["factory"], record["factory"]);
    assert_eq!(card["factoryHash"], profile["dex.factory_runtime_hash"]);
    assert_eq!(card["runtimeKeccak"], record["module_hash"]);
    assert!(
        profile["dex.module_runtime_hashes"]
            .as_array()
            .unwrap()
            .contains(&card["runtimeKeccak"])
    );
    assert_eq!(card["sourceBlock"], record["selector"]["blockHash"]);

    let data = card["data"].as_str().unwrap();
    let factory = card["factory"].as_str().unwrap();
    assert!(data.ends_with(&format!("{:0>64}", &factory[2..])));
    let bytes = alloy_primitives::hex::decode(&data[2..]).unwrap();
    assert_eq!(
        alloy_primitives::hex::encode(Sha256::digest(&bytes)),
        card["creationSha256"].as_str().unwrap()
    );

    // Принятая запись: и прямой вызов модуля, и шаг 29 V5 исполнились на обоих рынках Memebox Base.
    let cases = record["cases"].as_array().unwrap();
    for mode in ["module", "v5"] {
        for pool in [
            "0xa2b19417861c75ffc0ac68eb3e6a783f519130fe",
            "0xd63b9fe3bd001431bc61c043a71a9b75669adfdd",
        ] {
            assert!(
                cases.iter().any(|c| c["mode"] == mode && c["pool"] == pool),
                "нет записи {mode} для {pool}"
            );
        }
    }
}
