//! Файл: tests/alien_carbon_base_2026_11_29.rs
//! Что делает: запись узла Base (scripts/record_base_alien_carbon_2026-11-29.py, блок 63 568 916) по парам VIRTUAL и
//! DEGEN контроллера Alien Base Carbon (alien-carbon-base): развёртка та же, что принята в профиле (код прокси и
//! реализации из config/first_run_dex.json, version() = 6), ID пары = номер в pairs() + 1, слоты Pairs (53) = токены,
//! pair() и стратегии проходят все шаги pools/carbon.rs market(). У VIRTUAL и DEGEN есть и пара с нативным ETH, и пара
//! с WETH — после замены нативного ETH на WETH у них одинаковые токены (факт для разбора отказа живого бота).
//! Кто вызывает: cargo test. От чего зависит: tests/data/alien_carbon_base_2026-11-29.json, config/first_run_dex.json.

use serde_json::Value;

#[test]
fn alien_carbon_virtual_and_degen_pairs_pass_market_steps() {
    let d: Value =
        serde_json::from_str(include_str!("data/alien_carbon_base_2026-11-29.json")).unwrap();
    let profiles: Value =
        serde_json::from_str(include_str!("../config/first_run_dex.json")).unwrap();
    let p = &profiles
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["id"] == "alien-carbon-base" && r["chain_id"] == 8453)
        .unwrap()["settings"];
    assert_eq!(d["chain_id"], 8453);
    assert_eq!(d["controller.code_hash"], p["dex.factory_runtime_hash"]);
    assert_eq!(d["implementation"], p["dex.proxy_implementations"][0]);
    assert_eq!(
        d["implementation.code_hash"],
        p["dex.proxy_runtime_hashes"][0]
    );
    assert_eq!(d["version"], 6);
    let pairs = d["pairs"].as_array().unwrap();
    assert!(!pairs.is_empty());
    for r in pairs {
        assert!(
            r["mismatch"].as_array().unwrap().is_empty(),
            "{}",
            r["pair_id"]
        );
        assert_eq!(
            r["pair_id"].as_u64().unwrap(),
            r["index"].as_u64().unwrap() + 1
        );
        assert_eq!(r["slots"], r["tokens"]);
        assert_eq!(r["pair"][0], r["pair_id"]);
    }
    let native = "0xeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    let weth = "0x4200000000000000000000000000000000000006";
    for coin in ["VIRTUAL", "DEGEN"] {
        let with = |quote: &str| {
            pairs.iter().any(|r| {
                r["symbols"].as_array().unwrap().iter().any(|s| s == coin)
                    && r["tokens"].as_array().unwrap().iter().any(|t| t == quote)
            })
        };
        assert!(with(native) && with(weth), "{coin}");
    }
}
