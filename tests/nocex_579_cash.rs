//! Файл: tests/nocex_579_cash.rs
//! Что проверяет: решение 579, этап 3 (суд по critique-impl3 В3) — чистые части кассы (src/venues/bsc_dex/place_cash.rs)
//! без узла, на ЗАПИСАННЫХ ответах balanceOf своего узла (tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json,
//! eth_call USDT BSC balanceOf кошелька — ненулевой и нулевой ответ):
//! - due — к чтению только непрочитанные пары (кошелёк, токен) и пары с Transfer кошелька списка (чужой кошелёк — нет);
//! - note / held — ненулевой остаток в кассе (наибольший среди кошельков); нулевой — уходит из held, пара остаётся
//!   прочитанной (повторно не читается без Transfer).
//!
//! Т3 (касса и cycle_balance на узле) — ждёт записи п. 5 Prompt-servers-579-580 (docs/TASKS.md).
//! От чего зависит: venues/bsc_dex/place_cash.rs (Cash, note), node/abi.rs (IERC20).

use std::collections::{HashMap, HashSet};
use std::str::FromStr;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};
use serde_json::Value;

use arb::venues::bsc_dex::node::abi::IERC20;
use arb::venues::bsc_dex::place_cash::{Cash, note};

const USDT: &str = "0x55d398326f99059ff775485246999027b3197955";

/// Записанные balanceOf USDT: (кошелёк из входа вызова, остаток), и адрес другого вызванного контракта записи.
fn recorded() -> (Vec<(Address, U256)>, Address) {
    let rec: Vec<Value> =
        serde_json::from_str(&std::fs::read_to_string("tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json").unwrap()).unwrap();
    let calls = rec.iter().filter(|e| e["method"] == "eth_call");
    let mut got = Vec::new();
    let mut other = None;
    for e in calls {
        let to = e["params"][0]["to"].as_str().unwrap_or_default();
        let input = e["params"][0]["input"].as_str().unwrap_or_default();
        let res = e["result"].as_str().unwrap_or_default();
        if to.eq_ignore_ascii_case(USDT) && input.starts_with("0x70a08231") && res.len() == 66 {
            let call = IERC20::balanceOfCall::abi_decode(&Bytes::from_str(input).unwrap()).expect("вход balanceOf");
            let units = IERC20::balanceOfCall::abi_decode_returns(&Bytes::from_str(res).unwrap()).expect("ответ balanceOf");
            got.push((call.owner, units));
        } else if !to.eq_ignore_ascii_case(USDT) && other.is_none() {
            other = to.parse().ok();
        }
    }
    (got, other.expect("в записи есть вызов другого контракта"))
}

#[test]
fn cash_due_held_and_zero_on_recorded_balances() {
    let (rec, other) = recorded();
    let usdt: Address = USDT.parse().unwrap();
    let &(owner, full) = rec.iter().find(|x| !x.1.is_zero()).expect("ненулевой записанный остаток");
    let &(_, zero) = rec.iter().find(|x| x.1.is_zero() && x.0 == owner).expect("нулевой записанный остаток того же кошелька");
    let set = |v: Vec<(Address, Address)>| v.into_iter().collect::<HashSet<_>>();
    let none = HashSet::new();
    let c = Cash::default();
    assert_eq!(set(c.due(&[owner], &[usdt, other], &none)), set(vec![(owner, usdt), (owner, other)]), "всё непрочитанное");
    note(&c, owner, usdt, full);
    assert_eq!(c.held(), HashMap::from([(usdt, full)]));
    assert_eq!(c.due(&[owner], &[usdt, other], &none), vec![(owner, other)], "прочитанная пара не читается повторно");
    let dirty = HashSet::from([(owner, usdt), (other, usdt)]);
    assert_eq!(set(c.due(&[owner], &[usdt, other], &dirty)), set(vec![(owner, usdt), (owner, other)]), "Transfer — перечтение, чужой кошелёк — нет");
    note(&c, owner, usdt, zero);
    assert!(c.held().is_empty(), "нулевой остаток уходит из кассы");
    assert_eq!(c.due(&[owner], &[usdt], &none), Vec::<(Address, Address)>::new(), "нулевая пара прочитана");
}
