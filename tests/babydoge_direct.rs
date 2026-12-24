//! Файл: tests/babydoge_direct.rs
//! Что проверяет: П7 (решение 560, «Не установлено») — принимает ли пара BabyDogeSwap (BSC) прямой обмен, на записи публичного
//! узла tests/data/babydoge_direct_<дата>/record.json (tools/public_record/babydoge.py):
//! 1. шаг V2 исполнителя в самой паре с комиссией роутера, на 1 долю ниже и 3000 — откат «Not Allowed» у всех трёх пар в обе
//!    стороны; разбор бота (quote/v2_pair_sim.rs judge, check/quoter_fee_pair.rs words) называет это «обмен откатился иначе», а
//!    не «K» — пауза пары решением 560 не снимается;
//! 2. контроль: тот же pair.swap от роутера DEX проходит, от обычного адреса — нет: пара пускает только свой роутер.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bsc_dex::{check, quote::v2_pair_sim}. Моков нет.

use alloy_primitives::U256;
use rust_decimal::Decimal;
use serde_json::Value;

use arb::venues::bsc_dex::check::quoter_fee_pair::{FAILED, words};
use arb::venues::bsc_dex::check::simulate::CallResult;
use arb::venues::bsc_dex::quote::v2_pair_sim::judge;

/// Роутер DEX (dex.router профиля babydogeswap; docs/notes/v2-fee-router-2026-12-16.md).
const ROUTER: &str = "0xc9a0f685f39d05d835c369036251ee3aeaaf3c47";

/// Последняя запись. Паника — записи нет.
fn record() -> Value {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut dirs: Vec<_> = std::fs::read_dir(root)
        .unwrap()
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("babydoge_direct_")))
        .collect();
    dirs.sort();
    let dir = dirs.pop().expect("нет записи: tools/public_record/babydoge.py");
    serde_json::from_str(&std::fs::read_to_string(dir.join("record.json")).unwrap()).unwrap()
}

fn calls(row: &Value) -> Vec<CallResult> {
    serde_json::from_value(row["calls"].clone()).expect("итоги по типам бота")
}

#[test]
fn executor_step_is_refused_whatever_the_fee() {
    let rec = record();
    let mut sides = std::collections::BTreeSet::new();
    for s in rec["sims"].as_array().unwrap() {
        let pair = rec["pairs"].as_array().unwrap().iter().find(|p| p["pair"] == s["pair"]).unwrap();
        let token = s["token_in"].as_str().unwrap();
        let zero_in = pair["token0()"]["result"].as_str().unwrap().ends_with(&token[2..]);
        let amount: U256 = s["amount"].as_str().unwrap().parse().unwrap();
        let fee = (U256::from(1_000_000 - s["step_fee"].as_u64().unwrap()), U256::from(1_000_000));
        let sim = judge(&calls(s), zero_in, amount, fee, Decimal::ZERO);
        let (said, node) = words(&sim).unwrap_or_else(|| panic!("{} {token}: пара приняла обмен", s["pair"]));
        assert_eq!(said, FAILED, "{} {token}: {node}", s["pair"]);
        assert!(node.contains("Not Allowed"), "{} {token}: {node}", s["pair"]);
        sides.insert((s["pair"].to_string(), zero_in));
    }
    assert_eq!(sides.len(), 6, "три пары, обе стороны");
}

#[test]
fn only_the_router_may_swap() {
    let rec = record();
    let (mut router, mut other) = (0, 0);
    for c in rec["control"].as_array().unwrap() {
        let last = calls(c).pop().unwrap();
        if c["sender"] == ROUTER {
            assert!(last.ok(), "{}: роутеру отказано — {}", c["pair"], last.why());
            router += 1;
        } else {
            assert!(!last.ok() && last.why().contains("Not Allowed"), "{}: {}", c["pair"], last.why());
            other += 1;
        }
    }
    assert_eq!((router, other), (3, 3));
}
