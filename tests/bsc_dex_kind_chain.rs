//! Файл: tests/bsc_dex_kind_chain.rs
//! Что проверяет: аудит f9c83908, п. 8 — номера сетей убраны из кода пулов (pools/kind_chain.rs): сети видов DEX по
//! справочнику config/first_run_dex.json совпадают с прежними проверками кода (поведение не меняется):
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
    for (kinds, want) in [
        (&["algebra_integral_quickswap"][..], vec![base]),
        (&["solidly_v1"][..], vec![base]),
        (&["bunnyswap"][..], vec![base]),
        (&["safeswap_trade_module"][..], vec![eth]),
        (&["antfarm"][..], vec![eth]),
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
