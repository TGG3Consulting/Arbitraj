//! Файл: tests/ladder_path/overlay.rs
//! Что делает: ещё не развёрнутые контракты сквозного теста (решение 585 ч. 4): исполнитель ArbExecutor — сборка
//! contracts/out (exec/executor/code.rs) с владельцем — кошельком теста; модуль шага NablaModule / BrownFiModule — его
//! runtime из записи симуляции создания (tests/data/arbitrum_modules_sim_*: ответ первого вызова — код с immutable).
//! Узел теста отдаёт их код и подмешивает подмену в eth_call и eth_simulateV1 (node.rs) — в сети ничего не меняется.
//! Кто вызывает: tests/ladder_path_{585,launch}.rs. От чего зависит: node.rs, arb::venues::bsc_dex::exec::executor::code.

use std::collections::BTreeMap;

use alloy_primitives::{Address, B256, Bytes, keccak256};
use serde_json::Value;

use arb::venues::bsc_dex::exec::executor::code;

use super::node::Overlay;

/// Адреса теста: кода в сети по ним нет.
pub const EXECUTOR: &str = "0x00000000000000000000000000000000e8ec0585";
pub const MODULE: &str = "0x000000000000000000000000000000000d0d0585";
/// Кошелёк ключа примера EIP-155.
const WALLET: &str = "0x9d8a62f656a8d1615c1294fd71e9cfb3e4855a4f";

/// Исполнитель и модуль `name` из записи `sim` (папка tests/data). Возвращает: контракты теста и keccak кода модуля.
/// Паника — в записи нет случая модуля.
pub fn contracts(sim: &str, name: &str, wrapped: Address) -> (Overlay, B256) {
    let file = format!("{}/tests/data/{sim}/sim.json", env!("CARGO_MANIFEST_DIR"));
    let doc: Value = serde_json::from_str(&std::fs::read_to_string(&file).expect(&file)).unwrap();
    // Модуль V3: последний случай записи (у BrownFi фабрики идут V2, затем V3).
    let case = doc["cases"].as_array().unwrap().iter().rev().find(|c| c["name"] == name).expect(name);
<<<<<<< HEAD
    deployed(case["swap"][0]["returnData"].as_str().unwrap().to_string(), wrapped)
}

/// То же по готовому `runtime` модуля (hex; у книг — ответ создания из записи сцен). Паника — не hex.
pub fn deployed(runtime: String, wrapped: Address) -> (Overlay, B256) {
||||||| 279aa8aca
    let runtime = case["swap"][0]["returnData"].as_str().unwrap().to_string();
=======
    let runtime = case["swap"][0]["returnData"].as_str().unwrap().to_string();
    placed(runtime, wrapped)
}

/// Исполнитель и модуль с кодом `runtime`. Возвращает: контракты теста и keccak кода модуля.
pub fn placed(runtime: String, wrapped: Address) -> (Overlay, B256) {
>>>>>>> origin/arb/newfam
    let hash = keccak256(runtime.parse::<Bytes>().unwrap());
    let word = |a: Address| format!("{:#x}", a.into_word());
    let slots = BTreeMap::from([
        (format!("{:#x}", code::owner_slot().unwrap()), word(WALLET.parse().unwrap())),
        (format!("{:#x}", code::wnative_slot().unwrap()), word(wrapped)),
    ]);
    let map = BTreeMap::from([
        (EXECUTOR.to_string(), (code::runtime().unwrap().to_string(), slots)),
        (MODULE.to_string(), (runtime, BTreeMap::new())),
    ]);
    (map, hash)
}
