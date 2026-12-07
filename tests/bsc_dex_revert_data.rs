//! Файл: tests/bsc_dex_revert_data.rs
//! Что делает: общая функция данных отката check/revert_data.rs (error.data → hex в error.message → returnData) и её
//! потребители (check/pass_judge.rs revert_data, hook_revert, revert_text; check/probe_calls.rs late) — на записанных
//! ответах узлов, без сети:
//! 1. Base: tests/data/first_run_dex_2026-11-26/elfomo_executor_base.json — шаг eth_simulateV1 op-geth:
//!    `returnData = 0x`, `message = "execution reverted"`, данные только в `error.data` (0xaf610693). До правки данные
//!    терялись (из текста и returnData — пусто).
//! 2. Ethereum: tests/data/first_run_dex_2026-11-26/fermi_ethereum.json (Titan, min_plus_one) — Error(string) «ACF»
//!    только в error.data; revert_text и Revert::abi_decode читают причину.
//! 3. Base и Ethereum: tests/data/executor_v5_{base,ethereum}_2026-11-26/simulation_rpc.json — откаты с
//!    `error.data = "0x"`: пусто во всех источниках — None, не срок (late = false), разбор ответа не падает.
//! 4. BSC: tests/data/executor_v3_live_2026-11-17/calls.json — откат крючка WrappedError hex-текстом в error.message;
//!    без поля data (как разбирает tests/bsc_dex_pool_pass_401.rs) и с ним — те же байты, hook_revert узнаёт крючок.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::check::{revert_data, pass_judge, probe_calls, simulate}, serde_json.

use alloy::sol_types::{Revert, SolError};
use alloy_primitives::{Address, Bytes};
use serde_json::{Value, json};

use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::check::{pass_judge, probe_calls, revert_data};

/// JSON записи по пути от корня проекта. Ошибок нет (паника — файла нет или не JSON).
fn record(path: &str) -> Value {
    let p = format!("{}/{path}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&p).expect("запись")).expect("JSON")
}

/// Итог шага из записанного объекта ответа узла (как есть). Ошибок нет (паника — не по схеме CallResult).
fn result(v: &Value) -> CallResult {
    serde_json::from_value(v.clone()).expect("итог вызова")
}

#[test]
fn base_revert_data_only_in_error_data() {
    let rec = record("tests/data/first_run_dex_2026-11-26/elfomo_executor_base.json");
    let r = result(&rec["cases"][0]["results"]["wrong_market"]);
    assert!(!r.ok());
    assert!(r.return_data.is_empty(), "returnData пуст — данные не там");
    let e = r.error.as_ref().expect("error");
    assert_eq!(e.message, "execution reverted", "в тексте hex нет");
    let want: Bytes = "0xaf610693".parse().unwrap();
    assert_eq!(e.data.as_ref(), Some(&want));
    assert_eq!(revert_data::of(&r), Some(want.clone()));
    assert_eq!(pass_judge::revert_data(&r), Some(want));
    assert!(!probe_calls::late(&r));
}

#[test]
fn ethereum_error_string_only_in_error_data() {
    let rec = record("tests/data/first_run_dex_2026-11-26/fermi_ethereum.json");
    let r = result(&rec["simulations"]["Titan"]["cases"][0]["min_plus_one"]);
    assert!(!r.ok());
    assert!(r.return_data.is_empty());
    let data = revert_data::of(&r).expect("данные отката из error.data");
    assert_eq!(
        Revert::abi_decode(&data).expect("Error(string)").reason,
        "ACF"
    );
    assert!(!probe_calls::late(&r), "«ACF» — не срок");
    // Не WrappedError: текст отката — текст узла.
    assert_eq!(pass_judge::revert_text(&r), r.why());
}

#[test]
fn base_and_ethereum_empty_error_data_is_none() {
    for chain in ["base", "ethereum"] {
        let rec = record(&format!(
            "tests/data/executor_v5_{chain}_2026-11-26/simulation_rpc.json"
        ));
        let mut seen = 0;
        for row in rec.as_array().expect("массив") {
            if row["method"] != "eth_simulateV1" {
                continue;
            }
            for block in row["result"].as_array().expect("блоки") {
                for c in block["calls"].as_array().expect("вызовы") {
                    let r = result(c);
                    if r.ok() {
                        continue;
                    }
                    seen += 1;
                    let e = r.error.as_ref().expect("error");
                    assert_eq!(
                        e.data.as_ref().map(|d| d.len()),
                        Some(0),
                        "{chain}: data = 0x"
                    );
                    assert_eq!(revert_data::of(&r), None, "{chain}: данных нет нигде");
                    assert!(!probe_calls::late(&r));
                    assert_eq!(pass_judge::hook_revert(&r, Address::repeat_byte(1)), None);
                }
            }
        }
        assert!(seen > 0, "{chain}: в записи есть откаты");
    }
}

#[test]
fn bsc_hex_in_message_unchanged() {
    let calls = record("tests/data/executor_v3_live_2026-11-17/calls.json");
    let c = &calls[15];
    let err = &c["error"];
    let msg = err["message"].as_str().expect("message");
    let hex = &msg[msg.find("0x").expect("hex в тексте")..];
    let want: Bytes = hex.parse().expect("hex");
    let hook: Address = "0x70201397845fbe8283ed503a242d075d21abe1cf"
        .parse()
        .unwrap();
    let base = json!({ "status": "0x0", "returnData": c["returnData"], "gasUsed": "0x0" });
    // Без поля data (как узел BSC в разборе tests/bsc_dex_pool_pass_401.rs) и с полем из записи — те же байты.
    for with_data in [false, true] {
        let mut v = base.clone();
        v["error"] = if with_data {
            json!({ "code": err["code"], "message": msg, "data": err["data"] })
        } else {
            json!({ "code": err["code"], "message": msg })
        };
        let r = result(&v);
        assert_eq!(
            revert_data::of(&r),
            Some(want.clone()),
            "data = {with_data}"
        );
        let text = pass_judge::hook_revert(&r, hook).expect("откат крючка узнан");
        assert!(text.contains("Not allowed"), "{text}");
    }
    // Чистая функция: пустое error.data пропускается, не hex в тексте — пропускается.
    assert_eq!(
        revert_data::pick(Some(&[][..]), "execution reverted", &[]),
        None
    );
    assert_eq!(
        revert_data::pick(None, "execution reverted: ACF", &[1, 2]),
        Some(Bytes::from(vec![1u8, 2]))
    );
}
