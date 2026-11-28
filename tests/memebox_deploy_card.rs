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

    // Принятая запись (блок 62 262 756): прямой вызов модуля и шаг 29 V5 исполнились на двух рынках Memebox Base —
    // ZRO/ETH и пара WETH с наибольшим резервом WETH (0x30c4…ab21).
    let cases = record["cases"].as_array().unwrap();
    for mode in ["module", "v5"] {
        for pool in [
            "0xa2b19417861c75ffc0ac68eb3e6a783f519130fe",
            "0x30c40615e9ece9c574bbb0286fc86a6758c5ab21",
        ] {
            assert!(
                cases.iter().any(|c| c["mode"] == mode && c["pool"] == pool),
                "нет записи {mode} для {pool}"
            );
        }
    }
}

/// Свежая запись на пулах живого бота (scripts/record_memebox_base_live_2026-11-29.py, блок 63 564 396):
/// ZRO/ETH — прямой вызов модуля и шаг 29 V5 платят одинаково, минимум +1 откатывает обмен; BRETT/ETH — резерв
/// WETH 5 wei, обмена нет (пул пустой, записан с причиной).
#[test]
fn memebox_base_live_record_on_bot_pools() {
    let card = read(include_str!("../ui/src/assets/memebox-base.json"));
    let live = read(include_str!("data/memebox_base_live_2026-11-29.json"));
    assert_eq!(live["chain"], 8453);
    assert_eq!(live["module"]["module_hash"], card["runtimeKeccak"]);
    assert_eq!(live["module"]["factory"], card["factory"]);
    let cases = live["module"]["cases"].as_array().unwrap();
    let zro = "0xa2b19417861c75ffc0ac68eb3e6a783f519130fe";
    let paid = |mode: &str| -> Vec<(String, String)> {
        cases
            .iter()
            .filter(|c| c["mode"] == mode && c["pool"] == zro)
            .map(|c| {
                assert!(!c["buy"]["above"].is_null() && !c["sell"]["above"].is_null());
                (
                    c["buy"]["paid"].as_str().unwrap().to_owned(),
                    c["sell"]["paid"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    };
    let module = paid("module");
    assert_eq!(module.len(), 2);
    assert_eq!(module, paid("v5"));
    let brett = "0xd63b9fe3bd001431bc61c043a71a9b75669adfdd";
    assert!(cases.iter().all(|c| c["pool"] != brett));
    let skipped = live["skipped"].as_array().unwrap();
    assert!(!skipped.is_empty() && skipped.iter().all(|s| s["pool"] == brett));
    let market = live["markets"]
        .as_array()
        .unwrap()
        .iter()
        .find(|m| m["pool"] == brett)
        .unwrap();
    assert_eq!(market["reserves"][0], "5");
}
