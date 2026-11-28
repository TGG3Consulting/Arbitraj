//! Файл: tests/base_dex_read_2026_11_28.rs
//! Что делает: аудит живого бота 28.11.2026 (base_dex, узел Base reth) — регрессии на записанных данных:
//! - п. 2: отказ узла «out of gas» на пачке Multicall3 (текст журнала живого бота: «код -32003: out of gas: gas required
//!   exceeds: 50000000») распознаётся как предел газа (node/multicall_split.rs out_of_gas), деление пополам покрывает
//!   все вызовы без пропусков и не делит один вызов; запись узла Base (tests/data/base_dex_read_2026-11-28.json, скрипт
//!   scripts/record_base_dex_read_2026-11-28.py): одна пачка слов TickLens пула PancakeSwap V3 0x72ab…2d38 полосы ±70 %
//!   не влезает в 50 000 000 газа, одна половина тоже не влезает, а деление пополам до
//!   частей даёт 5 частей, каждая влезает;
//! - п. 6: сумма сверки V2-форка через исполнитель не меньше резерва входа пары — честная причина (quote/v2_pair_sim.rs
//!   over_reserve) на резервах записанной пары Base (tests/data/base_ethereum_v2_probes.json, rocketswap).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::{errors, node::multicall_split, quote::v2_pair_sim}, tests/data.

use alloy_primitives::U256;
use arb::core::types::PoolState;
use arb::venues::bsc_dex::errors::{Op, from_rpc};
use arb::venues::bsc_dex::node::multicall_split::{halves, out_of_gas};
use arb::venues::bsc_dex::quote::v2_pair_sim::over_reserve;
use serde_json::Value;

/// Текст отказа узла из журнала живого бота 28.11.2026 (pancakeswap-v3-base@base, пул ETH 0x72AB38…).
const LIVE: &str = "out of gas: gas required exceeds: 50000000";

#[test]
fn live_out_of_gas_is_split_and_other_errors_are_not() {
    let e = from_rpc(-32003, LIVE, "узел", Op::Read, "{}");
    assert!(out_of_gas(&e), "{}", e.message);
    // Откат вызова и прочие отказы узла пачку не делят.
    let reverted = from_rpc(3, "execution reverted", "узел", Op::Read, "{}");
    assert!(!out_of_gas(&reverted));
    let gone = from_rpc(-32000, "missing trie node", "узел", Op::Read, "{}");
    assert!(!out_of_gas(&gone));
}

#[test]
fn halves_cover_every_call_once() {
    assert_eq!(halves(&(0..1)), None);
    for n in 2..200usize {
        let mut todo: Vec<std::ops::Range<usize>> = std::iter::once(0..n).collect();
        let mut seen = vec![0u8; n];
        while let Some(r) = todo.pop() {
            match halves(&r) {
                Some((a, b)) => {
                    assert!(!a.is_empty() && !b.is_empty() && a.end == b.start);
                    todo.extend([a, b]);
                }
                None => seen[r.start] += 1,
            }
        }
        assert!(seen.iter().all(|&c| c == 1), "n = {n}");
    }
}

#[test]
fn recorded_base_tick_words_exceed_gas_cap_but_halves_fit() {
    let d: Value =
        serde_json::from_str(include_str!("data/base_dex_read_2026-11-28.json")).unwrap();
    let g = &d["pancake_v3_gas"];
    assert_eq!(d["chain_id"], 8453);
    assert_eq!(g["pool"], "0x72ab388e2e2f6facef59e3c3fa2c4e29011c2d38");
    let cap = 50_000_000u64;
    let full = &g["full"];
    // Целая пачка: узел не дал оценку в пределе или вызов с газом 50 000 000 отказал «out of gas».
    let over = full["estimateGas"].as_u64().is_none_or(|x| x > cap)
        && !full["call_50m_ok"].as_bool().unwrap();
    assert!(over, "{full}");
    // Одна половина влезает, другая — нет: деление продолжается (node/multicall_split.rs). Запись деления до частей,
    // которые влезают: части покрывают все слова подряд, без пропусков, и каждая влезла.
    assert!(g["first_half"]["call_50m_ok"].as_bool().unwrap());
    assert!(!g["second_half"]["call_50m_ok"].as_bool().unwrap());
    let words = g["words"].as_u64().unwrap();
    let mut parts: Vec<(u64, u64)> = g["split_parts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| {
            assert!(x["ok"].as_bool().unwrap(), "{x}");
            (x["from"].as_u64().unwrap(), x["to"].as_u64().unwrap())
        })
        .collect();
    parts.sort_unstable();
    assert!(parts.len() > 2);
    assert_eq!(parts.first().unwrap().0, 0);
    assert_eq!(parts.last().unwrap().1, words);
    assert!(parts.windows(2).all(|w| w[0].1 == w[1].0));
    // Те же границы даёт halves: каждая записанная часть — узел дерева деления пополам от 0..words.
    let mut tree: Vec<std::ops::Range<usize>> = std::iter::once(0..words as usize).collect();
    let mut nodes = Vec::new();
    while let Some(r) = tree.pop() {
        nodes.push((r.start as u64, r.end as u64));
        if let Some((a, b)) = halves(&r) {
            tree.extend([a, b]);
        }
    }
    assert!(parts.iter().all(|p| nodes.contains(p)));
}

#[test]
fn v2_executor_check_amount_not_below_pair_reserve_is_honest_short() {
    let probes: Value =
        serde_json::from_str(include_str!("data/base_ethereum_v2_probes.json")).unwrap();
    let p = probes
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["network"] == "base" && x["dex"] == "rocketswap")
        .unwrap();
    let r: Vec<U256> = p["reserves"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x.as_str().unwrap().parse().unwrap())
        .collect();
    let state = PoolState::V2 {
        reserve0: r[0],
        reserve1: r[1],
    };
    // Записанные суммы обмена проходили — они меньше резерва.
    for c in p["cases"].as_array().unwrap() {
        let amount: U256 = c["in"].as_str().unwrap().parse().unwrap();
        assert_eq!(over_reserve(&state, true, amount), None);
    }
    assert!(over_reserve(&state, true, r[0]).is_some());
    assert!(over_reserve(&state, false, r[1] + U256::from(1u8)).is_some());
    assert_eq!(over_reserve(&state, false, r[1] - U256::from(1u8)), None);
}
