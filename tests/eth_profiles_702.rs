//! Файл: tests/eth_profiles_702.rs
//! Что проверяет: решение 702 — совет первого запуска Ethereum (config/first_run_dex.json) равен действующему коду сети, запись
//! tests/data/eth_profiles_2026-12-27.json (финализированный блок, scripts/record_eth_profiles_1227.py):
//! - Nami: реализация и расширение плагина — те, что отвечают beacon и плагин; хеши — их код;
//! - LambdaClass (Goliath, Kaliber, TaurusFi): каждая роль и её реализация — адрес и хеш кода;
//! - Ekubo V3: ядро и расширения с кодом, история пулов с блока размещения;
//! - лесенки цен — до 800 USD, по возрастанию.
//!
//! Кто вызывает: cargo test. Моков нет.

use serde_json::Value;

fn json(raw: &str) -> Value {
    serde_json::from_str(raw).unwrap()
}

fn profile<'a>(all: &'a Value, id: &str) -> &'a Value {
    let hit = |p: &&Value| p["chain_id"] == 1 && p["id"] == id;
    &all.as_array().unwrap().iter().find(hit).unwrap_or_else(|| panic!("нет профиля {id}"))["settings"]
}

#[test]
fn the_advice_names_the_code_that_answers_on_ethereum() {
    let all = json(include_str!("../config/first_run_dex.json"));
    let rec = json(include_str!("data/eth_profiles_2026-12-27.json"));
    let hash = |a: &Value| rec["contracts"][a.as_str().unwrap()]["keccak256"].clone();

    let (nami, live) = (profile(&all, "nami"), &rec["roles"]["nami"]);
    assert_eq!(nami["dex.plugin_beacon"], live["beacon"]);
    for (key, role, at) in [("dex.plugin_implementation", "implementation", 1), ("dex.plugin_extension", "extension", 2)] {
        assert_eq!(nami[key], live[role], "{key}");
        assert_eq!(nami["dex.plugin_runtime_hashes"][at], hash(&live[role]), "{key}: хеш");
    }

    for name in ["goliath", "kaliber", "taurus"] {
        let p = profile(&all, &format!("{name}-lambda-ethereum"));
        for line in p["dex.propamm_roles"].as_array().unwrap() {
            let f: Vec<Value> = line.as_str().unwrap().split(' ').map(Value::from).collect();
            let live = &rec["roles"]["lambda"][name][f[0].as_str().unwrap()];
            assert_eq!((&f[1], &f[2]), (&live["address"], &hash(&f[1])), "{name}: {line}");
            assert_eq!(f.get(3).unwrap_or(&Value::Null), &live["implementation"], "{name}: {line}");
            if let Some(code) = f.get(4) {
                assert_eq!(code, &hash(&f[3]), "{name}: {line}");
            }
        }
    }

    let ekubo = profile(&all, "ekubo-v3-ethereum");
    let mut named = vec![ekubo["dex.ekubo_core"].clone(), ekubo["dex.ekubo_mev_capture"].clone(), ekubo["dex.ekubo_oracle"].clone()];
    for key in ["dex.ekubo_boosted_fees", "dex.ekubo_twamm"] {
        named.extend(ekubo[key].as_array().unwrap().iter().cloned());
    }
    assert_eq!(Value::from(named), rec["roles"]["ekubo"]);
    assert_eq!((&ekubo["dex.history_from_block"], &ekubo["dex.ekubo_twamm_horizon_s"]), (&Value::from(24_133_392), &Value::from(3600)));
}

#[test]
fn quoter_ladders_reach_the_working_trade_size() {
    let all = json(include_str!("../config/first_run_dex.json"));
    for id in [
        "eulerswap-v1-ethereum",
        "eulerswap-v2-ethereum",
        "1inch-aqua",
        "integral-size-ethereum",
        "cypher-v4-ethereum",
        "theorem-ethereum",
        "goliath-lambda-ethereum",
        "kaliber-lambda-ethereum",
        "taurus-lambda-ethereum",
        "metric-ethereum",
        "maverick-v1",
        "stabull-ethereum",
    ] {
        let list = profile(&all, id)["dex.pmm_ladder_usd"].as_array().unwrap();
        let points: Vec<u32> = list.iter().map(|v| v.as_str().unwrap().parse().unwrap()).collect();
        assert!(points.is_sorted() && points.last() == Some(&800), "{id}: {points:?}");
    }
}
