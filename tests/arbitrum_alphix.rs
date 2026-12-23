//! Файл: tests/arbitrum_alphix.rs
//! Что делает: решение 585 ч. 4 (проект newfam §3, запись R1) — Alphix (вид alphix_v4) на записи своего узла Arbitrum
//! (tests/data/arbitrum_alphix_<дата>/, tools/arbitrum_record/alphix.py; #[ignore], пока записи нет):
//! 1. ключ пула из getPoolKey() крючка (key.json) → PoolId бота (pools/key.rs id) = getPoolId() крючка и = id события
//!    Initialize PoolManager; флаги крючка (pools/hooks.rs info) — 0x20c0, группа B (факт для экрана и журнала);
//! 2. лесенка V4 Quoter с крючком (ladder.json): на каждом блоке и стороне выход растёт со входом (свойство, на
//!    котором стоит котировка OraclePmm по лесенке) и не нулевой;
//! 3. Г1 (лесенка меняется без событий пула): на блоках без событий пула (events.json) лесенка записана — тест печатает,
//!    менялась ли она (факт для per_block.rs; решение — по записи, тест не падает).
//!
//! Кто вызывает: cargo test. До записи — #[ignore]; снятие охраняет tests/record_ignore_guard.rs.
//! От чего зависит: arb::venues::bsc_dex::pools::{key, hooks}. Моков нет.

use std::path::PathBuf;

use alloy_primitives::aliases::I24;
use alloy_primitives::{Address, B256, U256};
use serde_json::Value;

use arb::core::types::HookGroup;
use arb::venues::bsc_dex::pools::hooks;
use arb::venues::bsc_dex::pools::key::{PoolKey, UniswapPoolKeyData};

/// Последняя по имени папка записи tests/data/arbitrum_alphix_*. Паника — записи нет.
fn data_dir() -> PathBuf {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("tests/data")
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| {
            p.file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with("arbitrum_alphix_"))
        })
        .collect();
    dirs.sort();
    dirs.pop().expect("нет записи: tools/arbitrum_record/alphix.py")
}

/// JSON файла записи. Паника — файла нет.
fn read(name: &str) -> Value {
    let text = std::fs::read_to_string(data_dir().join(name)).expect(name);
    serde_json::from_str(&text).expect("json")
}

fn addr(v: &Value) -> Address {
    v.as_str().expect("адрес").parse().expect("адрес")
}

fn num(v: &Value) -> U256 {
    v.as_str().expect("число строкой").parse().expect("число")
}

/// Ключ пула записи (поля getPoolKey()).
fn key(v: &Value) -> PoolKey {
    PoolKey::Uniswap(UniswapPoolKeyData {
        currency0: addr(&v["currency0"]),
        currency1: addr(&v["currency1"]),
        fee: v["fee"].as_u64().expect("fee") as u32,
        tick_spacing: I24::try_from(v["tickSpacing"].as_i64().expect("tickSpacing")).expect("int24"),
        hooks: addr(&v["hooks"]),
    })
}

#[test]
fn key_id_and_hook_flags_match_record() {
    let rec = read("key.json");
    let k = key(&rec["key"]);
    let id: B256 = rec["pool_id"].as_str().expect("pool_id").parse().expect("pool_id");
    assert_eq!(k.id(), id, "PoolId бота ≠ getPoolId() крючка");
    if let Some(init) = rec["initialize_id"].as_str() {
        assert_eq!(k.id(), init.parse::<B256>().expect("id"), "PoolId ≠ id события Initialize");
    }
    let h = hooks::info(&k);
    assert_eq!(h.raw_bits, 0x20c0, "флаги крючка Alphix");
    assert_eq!(h.group, HookGroup::B);
    assert_eq!(h.address, addr(&rec["hook"]));
}

#[test]
#[ignore = "код бота не зовёт: лесенка квотера сверяется с собой; путь бота — tests/ladder_path_585.rs (arb/newfam)"]
fn quoter_ladder_grows_with_input() {
    let rec = read("ladder.json");
    let rows = rec["rows"].as_array().expect("rows");
    assert!(!rows.is_empty(), "лесенка пуста");
    for row in rows {
        let mut last = U256::ZERO;
        let points = row["points"].as_array().expect("points");
        for p in points.iter().filter(|p| !p["amount_out"].is_null()) {
            let out = num(&p["amount_out"]);
            assert!(out > last, "блок {} сторона {}: выход не растёт", row["block"], row["zero_for_one"]);
            last = out;
        }
    }
    // Г1: лесенка на блоках без событий пула — факт для per_block.rs (печать, не проверка).
    let quiet: Vec<u64> = read("events.json")["quiet_blocks"]
        .as_array()
        .map(|a| a.iter().filter_map(|b| b.as_u64()).collect())
        .unwrap_or_default();
    let same = rows
        .windows(2)
        .filter(|w| quiet.contains(&w[1]["block"].as_u64().unwrap_or(0)))
        .filter(|w| w[0]["zero_for_one"] == w[1]["zero_for_one"])
        .filter(|w| w[0]["points"] == w[1]["points"])
        .count();
    println!("Г1: соседних блоков без событий с той же лесенкой — {same}");
}
