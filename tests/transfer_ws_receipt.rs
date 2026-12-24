//! Файл: tests/transfer_ws_receipt.rs
//! Что проверяет: П10 (решение 525, «Дедуп на записанных данных», «log_index») — один и тот же Transfer кошелька, пришедший
//! потоком WebSocket и прочитанный из квитанции, разбирается ботом (wallet/events_log.rs parse) в один и тот же перевод с одним
//! ключом (хеш транзакции, номер лога): множество ключей не растёт. Два Transfer одной монеты в одной транзакции — разные ключи.
//! Запись: публичный узел BSC, tests/data/transfer_ws_receipt_<дата> (tools/public_record/wallet_reads.py transfers); кошельки чужие.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bsc_dex::wallet::events_log. Моков нет.

use std::collections::HashSet;

use alloy::rpc::types::Log;
use alloy_primitives::Address;
use serde_json::Value;

use arb::venues::bsc_dex::wallet::events_log::{Move, parse};

/// Последняя запись. Паника — записи нет.
fn record() -> Value {
    let mut dirs: Vec<_> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data"))
        .unwrap()
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("transfer_ws_receipt_")))
        .collect();
    dirs.sort();
    let path = dirs.pop().expect("нет записи: tools/public_record/wallet_reads.py transfers").join("record.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// Переводы монеты записи у кошелька из списка логов, по номеру лога.
fn moves(logs: &Value, token: Address, wallet: Address) -> Vec<Move> {
    let logs: Vec<Log> = serde_json::from_value(logs.clone()).expect("логи узла");
    let mut out: Vec<Move> = logs
        .iter()
        .filter(|l| l.address() == token)
        .filter_map(|l| parse(l, wallet).expect("лог с хешем, блоком и номером"))
        .collect();
    out.sort_by_key(|m| m.key.1);
    out
}

#[test]
fn ws_and_receipt_give_the_same_moves() {
    let rec = record();
    let token: Address = rec["token"].as_str().unwrap().parse().unwrap();
    for (kind, least) in [("single", 1), ("double", 2)] {
        let list = rec[kind].as_array().unwrap();
        assert!(!list.is_empty(), "{kind}: в записи нет транзакций");
        for t in list {
            let wallet: Address = t["wallet"].as_str().unwrap().parse().unwrap();
            let (ws, receipt) = (moves(&t["ws"], token, wallet), moves(&t["receipt"]["logs"], token, wallet));
            assert_eq!(ws, receipt, "{}: поток и квитанция разошлись", t["tx"]);
            assert!(ws.len() >= least, "{}: переводов {}", t["tx"], ws.len());
            let keys: HashSet<_> = ws.iter().chain(&receipt).map(|m| m.key).collect();
            assert_eq!(keys.len(), ws.len(), "{}: ключей не столько, сколько переводов", t["tx"]);
        }
    }
}
