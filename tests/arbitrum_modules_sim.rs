//! Файл: tests/arbitrum_modules_sim.rs
//! Что делает: решение 585 ч. 4 (критика реализации п. 2, Б1) — модули шага contracts/NablaModule.sol и BrownFiModule.sol
//! ДО развёртывания на записи eth_simulateV1 (tools/arbitrum_record/modules_sim.py; модуль создан в симуляции из
//! contracts/out/newfam/*.json, вход — подменой слота баланса: у quote — модулю, у swap — кошельку, разные прогоны):
//! 1. каждый случай: обмен откатился — вход кошелька цел, на модуле ничего; прошёл — вход списан ровно на сумму, выход ≥
//!    minimum (1), на модуле ничего; BrownFi: обмен проходит тогда и только тогда, когда quote > 0, и quote = пришедшему;
//!    Nabla: тогда и только тогда, когда отвечает quote модуля; его ответ = ответу квотера Portal = пришедшему; откат
//!    ASSET_NOT_REGISTERED — ровно когда у роутера нет пула одного из активов (poolByAsset = 0); газ шага печатается;
//! 2. успешные обмены в записях есть у обоих модулей: BrownFi — блок 533860931 (сразу после живого Swap пары, цена Pyth
//!    свежая), Nabla — сеть Base (у Arbitrum торгуемой пары нет — README записей).
//!
//! Кто вызывает: cargo test.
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

/// Слово 0 ответа вызова. Паника — ответа нет.
fn word(hex: &Value) -> U256 {
    let h = hex.as_str().expect("ответ");
    U256::from_str_radix(&h[2..66], 16).expect("слово")
}

/// Вызовы прогона симуляции; первый — создание модуля. Паника — прогона нет или модуль не создан.
fn calls<'a>(c: &'a Value, run: &str) -> &'a Vec<Value> {
    let list = c[run].as_array().unwrap_or_else(|| panic!("{run}: нет ответа eth_simulateV1 ({c})"));
    assert_eq!(list[0]["status"], "0x1", "модуль не создан из сборки");
    list
}

/// Котировка того же входа — quote модуля: BrownFi — 0, если выхода нет; Nabla — откат, и он же у квотера Portal.
fn quoted(c: &Value) -> Option<U256> {
    let q = &calls(c, "quote")[1];
    if c["pair"].is_null() {
        let got = (q["status"] == "0x1").then(|| word(&q["returnData"]));
        assert_eq!(got, c["portal_quote"].get("result").map(word), "quote модуля ≠ квотеру Portal");
        return got;
    }
    assert_eq!(q["status"], "0x1", "quote модуля откатился");
    Some(word(&q["returnData"])).filter(|x| !x.is_zero())
}

/// Проверки одного случая (см. шапку). Возвращает: прошёл ли обмен. Паника — нарушение.
fn check(c: &Value) -> bool {
    let name = format!("{} {} → {}", c["name"], c["token_in"], c["token_out"]);
    let run = calls(c, "swap");
    let amount: U256 = c["amount"].as_str().expect("amount").parse().expect("amount");
    let [w_in, w_out, m_in, m_out] = [3, 4, 5, 6].map(|i: usize| word(&run[i]["returnData"]));
    let (swap, quote) = (&run[2], quoted(c));
    assert_eq!((m_in, m_out), (U256::ZERO, U256::ZERO), "{name}: остаток на модуле");
    let gas = u64::from_str_radix(swap["gasUsed"].as_str().expect("gasUsed").trim_start_matches("0x"), 16).expect("газ");
    println!("{name}: вход {amount}, обмен {}, котировка {quote:?}, пришло {w_out}, газ {gas}, ошибка {}", swap["status"], swap["error"]["message"]);
    if let Some(pools) = c["pools"].as_array() {
        let missing = pools.iter().any(|p| p.as_str().is_some_and(|x| x.trim_start_matches("0x").trim_matches('0').is_empty()));
        let said = swap["error"]["message"].as_str().is_some_and(|m| m.contains("ASSET_NOT_REGISTERED"));
        assert_eq!(missing, said, "{name}: причина отката не та, что у пулов роутера");
    }
    if swap["status"] != "0x1" {
        assert_eq!(w_in, amount, "{name}: откат, а вход кошелька не цел");
        assert_eq!(quote, None, "{name}: котировка есть, а обмен откатился");
        return false;
    }
    assert_eq!(w_in, U256::ZERO, "{name}: списано не ровно amount");
    assert!(w_out >= U256::from(1u8), "{name}: выход меньше minimum");
    assert_eq!(quote, Some(w_out), "{name}: котировка ≠ пришедшему");
    true
}

/// Случаи всех записей. Паника — случай без ответа (слот баланса, ошибка узла).
fn cases() -> Vec<Value> {
    let all: Vec<Value> = records().iter().flat_map(|r| r["cases"].as_array().expect("cases").clone()).collect();
    assert!(all.iter().all(|c| c["error"].is_null()), "в записи случай без ответа");
    all
}

#[test]
fn modules_keep_input_on_revert_and_leave_nothing() {
    for c in cases() {
        check(&c);
    }
}

#[test]
fn swap_success_on_record() {
    for module in ["BrownFiModule", "NablaModule"] {
        let ok = cases().iter().filter(|c| c["name"] == module).filter(|c| check(c)).count();
        assert!(ok > 1, "{module}: успешных обменов в записях {ok}");
    }
}
