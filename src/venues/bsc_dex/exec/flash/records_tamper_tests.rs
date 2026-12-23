//! Файл: venues/bsc_dex/exec/flash/records_tamper_tests.rs
//! Что делает: решение 579, этап 4 (суд 23.12; З-2, З-3 критики записей) — испорченная НАСТОЯЩАЯ запись живой симуляции
//! займа не проходит проверку Т9 (records_tests.rs codes_ok, derive): изменён код подмены; испорчен ответ узла (откат
//! вместо успеха, нет CycleDone, событие о другом кредиторе или с другой комиссией, чужой займ прошёл или откатился по
//! другой причине); проба приписана другому кредитору или сумме.
//! Кто вызывает: cargo test (модуль подключён в exec/flash/mod.rs под cfg(test)).
//! От чего зависит: exec/flash/{records_tests, deploy_gate}.rs, serde_json, tests/data записей.
//! Настройки: нет.

use serde_json::{Value, json};

use super::super::executor::code::Version;
use super::deploy_gate::Summary;
use super::records_tests::{codes_ok, derive, file, on_disk};

/// В2 на настоящей записи: код подмены изменён на байт (у любого адреса) или лишний код — проба не принимается.
#[test]
fn tampered_override_code_is_refused() {
    let r = on_disk().remove(0);
    let s: Summary = serde_json::from_str(&r.text).unwrap();
    let v = s.executor_version.as_deref().and_then(Version::parse).unwrap();
    let raw = file(&r.dir, "raw_rpc.json");
    let sim = raw.as_array().unwrap().iter().find(|e| e["method"] == "eth_simulateV1").unwrap();
    codes_ok(sim, v).unwrap();
    let over = |e: &Value| e["params"][0]["blockStateCalls"][0]["stateOverrides"].as_object().unwrap().clone();
    for addr in over(sim).keys() {
        let mut bad = sim.clone();
        let code = &mut bad["params"][0]["blockStateCalls"][0]["stateOverrides"][addr]["code"];
        *code = Value::String(format!("{}00", code.as_str().unwrap()));
        assert!(codes_ok(&bad, v).is_err(), "{addr}: чужой код принят");
    }
}

/// Проба Aave первой записи (в ней и чужой займ): summary.json, случай, проба.
fn aave() -> (Value, Value, Value) {
    let r = on_disk().remove(0);
    let sum: Value = serde_json::from_str(&r.text).unwrap();
    let case = sum["cases"][0].clone();
    assert!(case["lender"].as_str().unwrap().starts_with("aave_v3 "), "{}: первый случай — Aave", r.dir);
    let sim = file(&r.dir, "raw_rpc.json").as_array().unwrap().iter().find(|e| e["method"] == "eth_simulateV1").unwrap().clone();
    (sum, case, sim)
}

/// Ответ узла испорчен — выведенный итог уже не «принят»; целый ответ — принят.
#[test]
fn tampered_answer_is_refused() {
    let (sum, case, sim) = aave();
    assert_eq!(derive(&sim, &sum, &case), Ok((true, true)));
    let logs = sim["response"]["result"][0]["calls"][1]["logs"].as_array().unwrap();
    let n = logs.iter().rposition(|l| l["topics"].as_array().is_some_and(|t| t.len() == 3) && l["data"].as_str().unwrap().len() == 194);
    let ev = format!("1/logs/{}", n.expect("CycleDone в записи"));
    let other = json!(format!("0x{}", "00".repeat(32)));
    let zero = json!(format!("0x{}", "00".repeat(96)));
    for (path, bad) in [
        ("1/status".to_string(), json!("0x0")),
        ("1/logs".to_string(), json!([])),
        (format!("{ev}/address"), json!("0x0000000000000000000000000000000000000001")),
        (format!("{ev}/topics/0"), other.clone()),
        (format!("{ev}/topics/1"), other),
        (format!("{ev}/data"), zero),
        ("2/status".to_string(), json!("0x1")),
        ("2/error/message".to_string(), json!("execution reverted: repay")),
    ] {
        let mut x = sim.clone();
        *x.pointer_mut(&format!("/response/result/0/calls/{path}")).unwrap_or_else(|| panic!("нет {path}")) = bad;
        assert_ne!(derive(&x, &sum, &case), Ok((true, true)), "{path}: испорченный ответ принят");
    }
}

/// Проба не о своём случае — ошибка: другой кредитор, другая сумма, другой токен.
#[test]
fn case_is_bound_to_its_loan() {
    let (sum, case, sim) = aave();
    let mut c = case.clone();
    c["lender"] = sum["cases"][1]["lender"].clone();
    assert!(derive(&sim, &sum, &c).is_err_and(|w| w.contains("проба о займе")), "чужой кредитор");
    for (k, v) in [("amount", "1"), ("token", "0x0000000000000000000000000000000000000001")] {
        let mut s = sum.clone();
        s[k] = json!(v);
        assert!(derive(&sim, &s, &case).is_err(), "{k}");
    }
}
