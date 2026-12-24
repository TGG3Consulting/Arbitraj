//! Файл: tests/wallet_bases_record.rs
//! Что проверяет: П11 (Н-4 решения 563, Т3 решения 579) — чтение баз двух кошельков одной пачкой на записи публичного узла BSC
//! (tests/data/wallet_bases_<дата>, tools/public_record/wallet_reads.py balances): вызов aggregate3 бота (node/multicall.rs encode)
//! байт в байт равен отправленному узлу; разбор (decode, quote/cycle_held.rs by_wallet) даёт те же остатки, что balanceOf по
//! одному на том же блоке; база, которая balanceOf откатывает, названа без ответа и чтения кошельков не рвёт; касса
//! (place_cash.rs) держит только ненулевые. Кошельки — чужие публичные адреса.
//! Не покрыто: выбор кошельков и ключи (cycle_held::read) — нужен разблокированный сейф.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bsc_dex::{node, quote::cycle_held, place_cash}. Моков нет.

use std::collections::{HashMap, HashSet};

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256, hex};
use serde_json::Value;

use arb::venues::bsc_dex::node::{abi::IERC20, multicall};
use arb::venues::bsc_dex::place_cash::{Cash, note};
use arb::venues::bsc_dex::quote::cycle_held::by_wallet;

fn record() -> Value {
    let mut dirs: Vec<_> = std::fs::read_dir(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data"))
        .unwrap()
        .filter_map(|d| d.ok().map(|d| d.path()))
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("wallet_bases_")))
        .collect();
    dirs.sort();
    let path = dirs.pop().expect("нет записи: tools/public_record/wallet_reads.py balances").join("record.json");
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn list(v: &Value) -> Vec<Address> {
    v.as_array().unwrap().iter().map(|a| a.as_str().unwrap().parse().unwrap()).collect()
}

fn bytes(v: &Value) -> Bytes {
    hex::decode(v.as_str().unwrap()).unwrap().into()
}

#[test]
fn one_batch_equals_single_reads() {
    let rec = record();
    let (owners, bases) = (list(&rec["owners"]), list(&rec["bases"]));
    let calls: Vec<(Address, Bytes)> = owners
        .iter()
        .flat_map(|o| bases.iter().map(move |b| (*b, Bytes::from(IERC20::balanceOfCall { owner: *o }.abi_encode()))))
        .collect();
    assert_eq!(multicall::encode(&calls), bytes(&rec["input"]), "вызов бота не тот, что отправлен узлу");
    let got = multicall::decode(&bytes(&rec["result"]), calls.len()).expect("ответ aggregate3");
    let single: Vec<Option<U256>> = rec["single"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r.get("result").map(|h| U256::from_be_slice(&bytes(h))))
        .collect();
    let batch: Vec<Option<U256>> = got.iter().map(|a| a.as_ref().ok().map(|b| U256::from_be_slice(b))).collect();
    assert_eq!(batch, single, "пачка и чтения по одному разошлись");

    let (held, read, silent) = by_wallet(&bases, &got);
    let paid = |i: usize| single[i].is_some_and(|u| !u.is_zero());
    let want: HashSet<Address> = (0..calls.len()).filter(|i| paid(*i)).map(|i| calls[i].0).collect();
    assert!(!want.is_empty() && want.len() < bases.len(), "в записи нужны и остаток, и ноль");
    assert_eq!((held, read), (want.clone(), owners.len()));
    assert_eq!(silent, vec![*bases.last().unwrap()], "без ответа — только адрес без balanceOf");

    let cash = Cash::default();
    for (i, (token, _)) in calls.iter().enumerate() {
        if let Some(u) = single[i] {
            note(&cash, owners[i / bases.len()], *token, u);
        }
    }
    let kept: HashMap<Address, U256> = cash.held();
    assert_eq!(kept.keys().copied().collect::<HashSet<_>>(), want, "касса — только ненулевые");
}
