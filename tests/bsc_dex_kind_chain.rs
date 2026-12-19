//! Файл: tests/bsc_dex_kind_chain.rs
//! Что проверяет: аудит f9c83908, п. 8 — номера сетей убраны из кода пулов (pools/kind_chain.rs): сети видов DEX по
//! справочнику config/first_run_dex.json совпадают с прежними проверками кода (поведение не меняется; решение 585 — плюс
//! Arbitrum One у solidly_v1 и antfarm):
//! quickswap_plugin.rs (Base), safeswap_trade.rs, antfarm*.rs, brokerbot.rs, bundles.rs, degenswap.rs, empire.rs,
//! ammalgam*.rs (Ethereum), families.rs solidly_v1 и bunnyswap.rs (Base), ethervista_reserve.rs (Ethereum и Base).
//! Сети — по профилям settings/evm_profiles.rs. Хеш кода FRIEND в справочнике — тот, что записан с узла Base
//! (tests/data/first_run_dex_2026-11-26/base.json).
//! От чего зависит: pools/kind_chain.rs, settings/evm_profiles.rs, config/first_run_dex.json.

use arb::settings::evm_profiles;
use arb::venues::bsc_dex::pools::kind_chain::chains;
use serde_json::Value;

fn chain(venue: &str) -> u64 {
    evm_profiles::profile(venue).unwrap().evm_chain_id
}

#[test]
fn kinds_keep_previous_networks() {
    let (base, eth) = (chain("base_dex"), chain("eth_dex"));
    // Решение 585: строки Arbitrum One справочника (solidly_v1 — 3xcalibur, SolidLizard, Sterling, Solunea; antfarm —
    // Antfarm Arbitrum, исследование 19.12.2026) — сеть arb_dex в списке этих видов.
    let arb = chain("arb_dex");
    let mut base_arb = vec![base, arb];
    base_arb.sort_unstable();
    let mut eth_arb = vec![eth, arb];
    eth_arb.sort_unstable();
    for (kinds, want) in [
        (&["algebra_integral_quickswap"][..], vec![base]),
        (&["solidly_v1"][..], base_arb),
        (&["bunnyswap"][..], vec![base]),
        (&["safeswap_trade_module"][..], vec![eth]),
        (&["antfarm"][..], eth_arb),
        (&["aktionariat"][..], vec![eth]),
        (&["bundles_swap_v5"][..], vec![eth]),
        (&["degenswap_module"][..], vec![eth]),
        (
            &["empire_v2", "empire_nominal", "empire_module"][..],
            vec![eth],
        ),
        (&["ammalgam_dlex"][..], vec![eth]),
    ] {
        assert_eq!(chains(kinds), want, "{kinds:?}");
    }
    let mut both = vec![eth, base];
    both.sort_unstable();
    assert_eq!(chains(&["ethervista_native"]), both);
}

#[test]
fn bunny_token_hash_is_the_recorded_code() {
    let dir: Value = serde_json::from_str(include_str!("../config/first_run_dex.json")).unwrap();
    let row = dir
        .as_array()
        .unwrap()
        .iter()
        .find(|e| e["settings"]["dex.kind"] == "bunnyswap")
        .unwrap();
    let token = row["settings"]["dex.bunny_token"].as_str().unwrap();
    let rec: Value =
        serde_json::from_str(include_str!("data/first_run_dex_2026-11-26/base.json")).unwrap();
    let found = find_hash(&rec, token).expect("код FRIEND в записи узла");
    assert_eq!(row["settings"]["dex.bunny_token_runtime_hash"], found);
}

/// keccak256 кода адреса в записи (объект «адрес → {bytes, keccak256}» на любом уровне).
fn find_hash(v: &Value, addr: &str) -> Option<Value> {
    match v {
        Value::Object(m) => m
            .get(addr)
            .and_then(|x| x.get("keccak256").cloned())
            .or_else(|| m.values().find_map(|x| find_hash(x, addr))),
        Value::Array(a) => a.iter().find_map(|x| find_hash(x, addr)),
        _ => None,
    }
}

/// Аудит f9c83908, п. 9: уровни комиссии getPair(a, b, fee) Bundles / Antfarm в справочнике (dex.v3_fee_tiers) —
/// уровни записанной фабрики Bundles и все уровни зарегистрированных пар Antfarm (архивы узла Ethereum); комиссия
/// пары Ring — dex.v2_fee_pct 0,3 % (= прежние 3000 пипсов).
#[test]
fn bundles_and_antfarm_tiers_match_recorded_factories() {
    let dir: Value = serde_json::from_str(include_str!("../config/first_run_dex.json")).unwrap();
    let row = |kind: &str| -> &Value {
        dir.as_array()
            .unwrap()
            .iter()
            .find(|e| e["settings"]["dex.kind"] == kind)
            .unwrap()
    };
    let tiers = |kind: &str| -> Vec<u64> {
        row(kind)["settings"]["dex.v3_fee_tiers"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap().parse().unwrap())
            .collect()
    };
    let gz =
        |b: &[u8]| -> Value { serde_json::from_reader(flate2::read::GzDecoder::new(b)).unwrap() };
    let bundles = gz(include_bytes!(
        "data/first_run_dex_2026-11-26/bundles_ethereum_directory.json.gz"
    ));
    let recorded: Vec<u64> = bundles["fees"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_u64().unwrap())
        .collect();
    assert_eq!(tiers("bundles_swap_v5"), recorded);
    let antfarm = gz(include_bytes!(
        "data/first_run_dex_2026-11-26/antfarm_ethereum_registry.json.gz"
    ));
    let listed = tiers("antfarm");
    for p in antfarm["pairs"].as_array().unwrap() {
        assert!(
            listed.contains(&p["fee"].as_u64().unwrap()),
            "{}",
            p["pair"]
        );
    }
    assert_eq!(row("ring_few_v2")["settings"]["dex.v2_fee_pct"], "0.3");
    assert_eq!(
        row("ring_few_v2")["settings"]["dex.ring_final_probe_ms"],
        12000
    );
}
