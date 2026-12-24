//! Файл: tests/arbitrum_renegade_receipts.rs
//! Что делает: решение 585 ч. 4 (группа 3, проект newfam §6, запись R4) — на записи своего узла Arbitrum
//! (tests/data/arbitrum_rfq_txs_<дата>/renegade.json, tools/arbitrum_record/rfq_txs.py --which renegade) проверяет
//! допущение venues/bsc_dex/rfq_api/proof.rs: ABI Darkpool v2 в официальных источниках нет, поэтому обмен
//! подтверждается только переводами кошелька отправителя — у успешной транзакции на Darkpool, где отправитель отдал
//! ровно один токен и получил ровно один другой, обе суммы ненулевые и токены разные (внешнее совпадение). Сколько
//! таких транзакций в записи — печатается; ноль — не проверка (запись 24.12.2026: ноль, тест под #[ignore]).
//! Кто вызывает: cargo test. Метка — tests/data/record_ignore_table.tsv.
//! От чего зависит: запись tests/data. Моков нет.

use std::collections::BTreeMap;
use std::path::PathBuf;

use alloy_primitives::{Address, B256, U256, keccak256};
use serde_json::Value;

/// Последняя по имени папка tests/data/arbitrum_rfq_txs_* с renegade.json. Паника — записи нет.
fn record() -> Value {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/data");
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .expect("tests/data")
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("arbitrum_rfq_txs_")))
        .filter(|p| p.join("renegade.json").exists())
        .collect();
    dirs.sort();
    let dir = dirs.pop().expect("нет записи: tools/arbitrum_record/rfq_txs.py --which renegade");
    serde_json::from_str(&std::fs::read_to_string(dir.join("renegade.json")).expect("файл")).expect("JSON")
}

#[test]
#[ignore = "в записи 24.12.2026 ни одной транзакции прямо на Darkpool: обмены идут через чужие контракты, последний лог — блок 479383931"]
fn renegade_match_is_seen_by_wallet_transfers() {
    let rec = record();
    let pool: Address = rec["contract"].as_str().and_then(|s| s.parse().ok()).expect("contract");
    let transfer = B256::from(keccak256("Transfer(address,address,uint256)"));
    let mut matches = 0;
    for tx in rec["txs"].as_array().expect("txs") {
        let to: Option<Address> = tx["tx"]["to"].as_str().and_then(|s| s.parse().ok());
        let from: Address = tx["tx"]["from"].as_str().and_then(|s| s.parse().ok()).expect("from");
        if tx["receipt"]["status"].as_str() != Some("0x1") || to != Some(pool) {
            continue;
        }
        let (mut out, mut inn) = (BTreeMap::<Address, U256>::new(), BTreeMap::<Address, U256>::new());
        for l in tx["receipt"]["logs"].as_array().expect("logs") {
            let t = |i: usize| l["topics"][i].as_str().and_then(|s| s.parse::<B256>().ok());
            if t(0) != Some(transfer) {
                continue;
            }
            let token: Address = l["address"].as_str().and_then(|s| s.parse().ok()).expect("address");
            let (f, r) = (Address::from_word(t(1).expect("from")), Address::from_word(t(2).expect("to")));
            let v = U256::from_str_radix(l["data"].as_str().unwrap_or("0x0").trim_start_matches("0x"), 16).unwrap_or_default();
            if f == from {
                *out.entry(token).or_default() += v;
            }
            if r == from {
                *inn.entry(token).or_default() += v;
            }
        }
        if out.len() == 1 && inn.len() == 1 {
            let ((a, x), (b, y)) = (out.iter().next().expect("out"), inn.iter().next().expect("in"));
            assert!(a != b && !x.is_zero() && !y.is_zero(), "{}: совпадение без двух разных ненулевых переводов", tx["hash"]);
            matches += 1;
        }
    }
    println!("Renegade: внешних совпадений кошелька в записи — {matches}");
    assert!(matches > 0, "ни одного внешнего совпадения — допущение не проверено");
}
