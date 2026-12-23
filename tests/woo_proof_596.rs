//! Файл: tests/woo_proof_596.rs
//! Что делает: решение 596 — WooFi идёт шагом WOO исполнителя только по записи обмена на живом пуле: принятые тройки
//! (версия, сеть, реализация), испорченная запись, calldata шага бота = записанной, порядок причин «сначала запись, потом
//! исполнитель» и закрытие в трёх местах (usable, missing, missing_at).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (настройки на настоящей SQLite), tests/data/first_run_dex_2026-11-26/woofi_base.json,
//! tests/data/woofi_chains_2026-12-23, arb::venues::bsc_dex::exec::executor.

mod route_common;

use alloy_primitives::{Address, U256, address};
use arb::gateway::errors::ErrorCode;
use arb::settings::value::Scope;
use arb::venues::bsc_dex::check::probe_exec::no_path;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::executor::call::ExecCall;
use arb::venues::bsc_dex::exec::executor::callback_at::missing_at;
use arb::venues::bsc_dex::exec::executor::code::Version;
use arb::venues::bsc_dex::exec::executor::kind::{Params, StepSpec, encode};
use arb::venues::bsc_dex::exec::executor::woo_proof::{accepted, check};
use arb::venues::bsc_dex::pools::exec_callback::{missing, usable};
use arb::venues::bsc_dex::pools::families;
use serde_json::{Value, json};

/// Реализация WooPPV2 (слот EIP-1967) — одна на Base, BSC и Arbitrum в записях.
const IMPL: Address = address!("0x7b5fdb8c89a616d319202704b0ea18b168654281");
const BASE_V5: &str = "tests/data/first_run_dex_2026-11-26/woofi_base.json";

fn chains(name: &str) -> String {
    format!("tests/data/woofi_chains_2026-12-23/{name}.json")
}

fn record(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// T-E1: открыто ровно то, что записано.
#[test]
fn only_recorded_triples_are_open() {
    for (path, v, chain) in [
        (BASE_V5.to_string(), Version::V5, 8453),
        (chains("base_v6"), Version::V6, 8453),
        (chains("bsc_v5"), Version::V5, 56),
        (chains("bsc_v6"), Version::V6, 56),
        (chains("arbitrum_v5"), Version::V5, 42161),
        (chains("arbitrum_v6"), Version::V6, 42161),
    ] {
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(check(&text), Ok((v, chain, IMPL)), "{path}");
        assert!(accepted(v, chain, IMPL), "{path}");
    }
    for v in [Version::V1, Version::V2, Version::V3, Version::V4] {
        assert!(!accepted(v, 8453, IMPL));
    }
    assert!(!accepted(Version::V5, 1, IMPL), "Ethereum: записи нет — WooPPV2 там нет");
    assert!(!accepted(Version::V5, 8453, Address::repeat_byte(1)));
}

/// T-E2: испорченное поле любой записи — запись не принята.
#[test]
fn a_broken_record_is_refused() {
    let good = record(BASE_V5);
    let edits: [(&str, Value); 9] = [
        ("/runtime_file_sha256", json!("00")),
        ("/raw_slot", json!(format!("0x{:064x}", 1))),
        ("/paused", json!(true)),
        ("/cases/0/received", json!("1")),
        ("/cases/0/results/exact/status", json!("0x0")),
        ("/cases/0/results/above/status", json!("0x1")),
        ("/cases/0/results/executor_in/returnData", json!(format!("0x{:064x}", 1))),
        ("/cases/0/results/out_after/returnData", json!(format!("0x{:064x}", 1))),
        ("/cases/0/parent_hash", json!("0x00")),
    ];
    for (path, value) in edits {
        let mut bad = good.clone();
        *bad.pointer_mut(path).unwrap() = value;
        // received — справочное поле записи: решают ответы узла.
        assert_eq!(check(&bad.to_string()).is_ok(), path.ends_with("received"), "{path}");
    }
    let mut one_side = good.clone();
    let cases = one_side["cases"].as_array_mut().unwrap();
    let source = cases[0]["source"].clone();
    cases.retain(|c| c["source"] == source);
    assert!(check(&one_side.to_string()).is_err(), "нет обратной стороны");
}

/// T-E3: calldata шага WOO, как её строит бот, — ровно записанная.
#[test]
fn the_bot_builds_the_recorded_call() {
    for path in [BASE_V5.to_string(), chains("bsc_v6"), chains("arbitrum_v5")] {
        let r = record(&path);
        let a = |v: &Value| v.as_str().unwrap().parse::<Address>().unwrap();
        for c in r["cases"].as_array().unwrap() {
            let (token_in, token_out) = (a(&c["source"]), a(&c["target"]));
            let step = StepSpec {
                params: Params::Woo,
                pool: a(&r["woo"]),
                token_in,
                token_out,
                share_bps: 10_000,
            };
            let call = ExecCall {
                executor: a(&r["executor"]),
                token_in,
                amount_in: c["input"].as_str().unwrap().parse().unwrap(),
                token_out,
                min_out: c["received"].as_str().unwrap().parse().unwrap(),
                deadline: U256::from(r["deadline"].as_u64().unwrap()),
                steps: vec![encode(&step).unwrap()],
                first_step_llamma: false,
                native: None,
                gated: vec![],
            };
            // Вызовы записи: approve, query, балансы до (2), минимум + 1, точный минимум, …
            assert_eq!(c["calls"][5]["data"].as_str().unwrap(), call.data().to_string());
        }
    }
}

async fn set(c: &Ctx, name: &str, v: Value) {
    let s = Scope::Dex("woofi-592".into());
    c.settings.set(name, s, Some(v), "тест").await.unwrap();
}

/// T-E4, T-E5: без записи — NoRoute во всех трёх местах; запись есть, исполнителя нет — NotConfigured (развернуть).
#[tokio::test]
async fn record_first_then_executor() {
    let c = route_common::ctx().await;
    let f = families::make("woofi-592", "woofi_v2").unwrap();
    let p = route_common::parts().await;
    let mut e = p.registry.all().remove(0);
    e.family = f;
    set(&c, "dex.kind", json!("woofi_v2")).await;
    for other in [None, Some(json!(Address::repeat_byte(1).to_string()))] {
        if let Some(v) = other {
            set(&c, "dex.pool_implementation", v).await;
        }
        assert!(missing(&c, f).is_some());
        assert!(missing_at(&c, f, Version::V5).is_some());
        assert!(!usable(&c, f, Some(Version::V5)));
        assert_eq!(no_path(&c, &e).code, ErrorCode::NoRoute);
    }
    set(&c, "dex.pool_implementation", json!(IMPL.to_string())).await;
    assert_eq!(missing(&c, f), None, "исполнителя нет — это скажет no_path");
    assert_eq!(no_path(&c, &e).code, ErrorCode::NotConfigured);
    assert_eq!(missing_at(&c, f, Version::V5), None);
    assert!(usable(&c, f, Some(Version::V5)) && usable(&c, f, Some(Version::V6)));
    assert!(!usable(&c, f, Some(Version::V4)) && !usable(&c, f, None));
    let why = missing_at(&c, f, Version::V4).unwrap();
    assert!(why.contains("v5") && why.contains("v4"), "{why}");
}
