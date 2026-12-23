//! Файл: tests/arbitrum_modules_sim.rs
//! Что делает: решение 585 ч. 4 (критика реализации п. 2) — модули шага contracts/NablaModule.sol и BrownFiModule.sol
//! ДО развёртывания на записи eth_simulateV1 (tools/arbitrum_record/modules_sim.py; модуль создан в симуляции из
//! contracts/out/newfam/*.json, вход кошельку — подменой слота баланса):
//! 1. на каждой записи (в т.ч. публичный узел 19.12.2026, где цены устарели): модуль создан; обмен откатился — вход
//!    кошелька цел (баланс = сумма), на модуле ничего; обмен прошёл — вход списан ровно на сумму, выход ≥ minimum (1),
//!    на модуле ничего, у BrownFi quote = пришедшее; газ шага печатается;
//! 2. #[ignore] до записи с успешным обменом: хотя бы один успешный обмен (свежая цена на цепи) — те же проверки.
//!
//! Кто вызывает: cargo test. Снятие метки охраняет tests/record_ignore_guard.rs (поле "swap_ok": true).
//! От чего зависит: только запись (формат — modules_sim.py). Моков нет.

use std::path::PathBuf;

use alloy_primitives::U256;
use serde_json::Value;

/// Все записи tests/data/arbitrum_modules_sim_*/sim.json. Паника — ни одной.
fn records() -> Vec<Value> {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut out = Vec::new();
    for d in std::fs::read_dir(&root).expect("tests/data").filter_map(|d| d.ok()) {
        let p = d.path();
        if p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("arbitrum_modules_sim_")) {
            let text = std::fs::read_to_string(p.join("sim.json")).expect("sim.json");
            out.push(serde_json::from_str(&text).expect("json"));
        }
    }
    assert!(!out.is_empty(), "нет записи: tools/arbitrum_record/modules_sim.py");
    out
}

/// Слово 0 ответа вызова симуляции. Паника — нет ответа.
fn word(call: &Value) -> U256 {
    let h = call["returnData"].as_str().expect("returnData");
    U256::from_str_radix(&h[2..66], 16).expect("слово")
}

/// Проверки одного случая (см. шапку). Возвращает: прошёл ли обмен. Паника — нарушение.
fn check(c: &Value) -> bool {
    let name = c["name"].as_str().unwrap_or("?");
    let calls = c["result"][0]["calls"].as_array().unwrap_or_else(|| panic!("{name}: нет ответа eth_simulateV1"));
    assert_eq!(calls[0]["status"], "0x1", "{name}: модуль не создан из сборки");
    let at = c["swap_at"].as_u64().expect("swap_at") as usize;
    let amount: U256 = c["amount"].as_str().expect("amount").parse().expect("amount");
    let (swap, w_in, w_out) = (&calls[at], word(&calls[at + 1]), word(&calls[at + 2]));
    assert_eq!(word(&calls[at + 3]), U256::ZERO, "{name}: вход остался на модуле");
    assert_eq!(word(&calls[at + 4]), U256::ZERO, "{name}: выход остался на модуле");
    let gas = u64::from_str_radix(swap["gasUsed"].as_str().unwrap_or("0x0").trim_start_matches("0x"), 16).unwrap_or(0);
    println!("{name}: обмен {} газ {gas}, ошибка {}", swap["status"], swap["error"]["message"]);
    if swap["status"] != "0x1" {
        assert_eq!(w_in, amount, "{name}: откат, а вход кошелька не цел");
        return false;
    }
    assert_eq!(w_in, U256::ZERO, "{name}: списано не ровно amount");
    assert!(w_out >= U256::from(1u8), "{name}: выход меньше minimum");
    if !c["quote_pair"].is_null() {
        assert_eq!(word(&calls[2]), w_out, "{name}: quote ≠ пришедшему");
    }
    true
}

#[test]
fn modules_keep_input_on_revert_and_leave_nothing() {
    for rec in records() {
        for c in rec["cases"].as_array().expect("cases").iter().filter(|c| c["error"].is_null()) {
            check(c);
        }
    }
}

#[test]
#[ignore = "нет записи: успешный обмен модуля (свежая цена на цепи) — tools/arbitrum_record/modules_sim.py"]
fn swap_success_on_record() {
    let ok = records()
        .iter()
        .flat_map(|r| r["cases"].as_array().cloned().unwrap_or_default())
        .filter(|c| c["error"].is_null())
        .filter(check)
        .count();
    assert!(ok > 0, "успешного обмена в записи нет");
}
