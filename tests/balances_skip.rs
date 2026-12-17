//! Файл: tests/balances_skip.rs
//! Что делает: решение 568 (С9, К16, И14) — сбой одного токена не роняет балансы кошелька DEX: откат balanceOf
//! (Multicall3 success = false), ответ не по ABI (success = true с пустыми данными — адрес без кода) и отказ decimals()
//! — пропуск только этого токена с видом причины; откат getEthBalance (газ, первый вызов) — ошибка всего вызова; сбой
//! узла (HTTP 429 и 400, «header not found», −32005, result не hex) — не ошибка токена, а ошибка всего чтения, как
//! раньше (ревью этапа 4, balances_token::token_answer).
//! 1) recorded_pieces — на уже записанных ответах: eth_getBalance и balanceOf USDT своего узла BSC
//!    (tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json, блок 0x810f45b, без подмены состояния), откат QuoterV2
//!    «Unexpected error» и ответ 429 из журнала живого запуска (tests/bsc_dex_live_fixes.rs,
//!    tests/bsc_dex_multicall_failover.rs); пустой ответ — адрес без кода (в той же записи eth_getCode = «0x»).
//!    Ответ aggregate3 собирается из этих частей по ABI Multicall3 — как в tests/bsc_dex_multicall_failover.rs.
//! 2) live_record — живой случай сети Ethereum (TRBOLD 0x0ba4…a2e5 и SENSO 0xc19b…bd1 откатывают decimals(), у
//!    ASTRADAOOLD 0x7e9c…3e23 нет кода) целиком с узла: tests/data/balances_skip/record.json. Записи пока нет (узлы из
//!    песочницы недоступны) — коллектор tools/bsc_record/balances_skip.py, до записи — #[ignore].
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::wallet::{balances_mc::units, balances_token::token_answer}, node (multicall,
//! jsonrpc, call, abi), errors (from_http). Моков нет.

use std::str::FromStr;

use alloy::sol_types::SolValue;
use alloy_primitives::{Bytes, U256};
use serde_json::Value;

use arb::venues::bsc_dex::errors::{Op, from_http};
use arb::venues::bsc_dex::node::abi::IERC20;
use arb::venues::bsc_dex::node::multicall::{IMulticall3, decode};
use arb::venues::bsc_dex::node::rpc::SOURCE;
use arb::venues::bsc_dex::node::{call, jsonrpc};
use arb::venues::bsc_dex::wallet::balances_mc::units;
use arb::venues::bsc_dex::wallet::balances_token::{DECIMALS, NOT_ABI, REVERTED, token_answer};

/// Откат QuoterV2 «Unexpected error», записанный с узла BSC (tests/bsc_dex_live_fixes.rs).
const UNEXPECTED: &str = "0x08c379a000000000000000000000000000000000000000000000000000000000000000200000000000000000000000000000000000000000000000000000000000000010556e6578706563746564206572726f7200000000000000000000000000000000";
const RAW_RPC: &str = "tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json";
const RECORD: &str = "tests/data/balances_skip/record.json";

/// Ответ узла (JSON-RPC целиком) так, как его разбирает бот: Ok(байты result) или ошибка шлюза (errors.rs from_rpc).
fn node_answer(resp: &Value) -> Result<Bytes, arb::gateway::errors::GatewayError> {
    let raw = jsonrpc::parse_text(&resp.to_string(), SOURCE, Op::Read)?;
    jsonrpc::decode::<Bytes>(&raw, SOURCE)
}

/// Ответ Multicall3 по вызовам: (success, returnData).
fn aggregate(list: Vec<(bool, Bytes)>) -> Vec<Result<Bytes, String>> {
    let n = list.len();
    let answer = list
        .into_iter()
        .map(|(success, data)| IMulticall3::Result {
            success,
            returnData: data,
        })
        .collect::<Vec<_>>()
        .abi_encode();
    decode(&answer, n).unwrap()
}

#[test]
fn recorded_pieces() {
    let rec: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(RAW_RPC).unwrap()).unwrap();
    let find = |m: &str, input: &str| {
        rec.iter()
            .find(|e| {
                e["method"] == m
                    && e["params"].as_array().unwrap().len() == 2
                    && (input.is_empty() || e["params"][0]["input"] == input)
            })
            .unwrap()["result"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let wei = U256::from_str(&find("eth_getBalance", "")).unwrap();
    let usdt = Bytes::from_str(&find(
        "eth_call",
        "0x70a082310000000000000000000000005fd1559888e188505049b13648b605b242e5eb3a",
    ))
    .unwrap();
    assert_eq!(
        find("eth_getCode", ""),
        "0x",
        "в записи есть адрес без кода"
    );
    let revert = Bytes::from_str(UNEXPECTED).unwrap();

    // Газ, USDT, откат, адрес без кода: пропуск только двух сбойных токенов, у каждого — свой вид причины.
    let raw = aggregate(vec![
        (true, Bytes::from(wei.abi_encode())),
        (true, usdt.clone()),
        (false, revert.clone()),
        (true, Bytes::new()),
    ]);
    let (gas, got) = units(raw).unwrap();
    assert_eq!(gas, wei);
    assert_eq!(
        got[0].as_ref().unwrap(),
        &call::decode::<IERC20::balanceOfCall>(&usdt).unwrap()
    );
    assert_eq!(got[1].as_ref().unwrap_err().why, REVERTED);
    assert!(got[1].as_ref().unwrap_err().text.contains("08c379a0"));
    assert_eq!(got[2].as_ref().unwrap_err().why, NOT_ABI);

    // Откат первого вызова (газ) — ошибка всего вызова, как до решения 568.
    let raw = aggregate(vec![(false, revert), (true, usdt.clone())]);
    assert!(units(raw).is_err());

    // Одиночные вызовы (dex.multicall3 не задан; decimals — balances_token::decimals): ответ узла так, как его отдаёт
    // rpc::call. Откат — пропуск токена (REVERTED / DECIMALS), пустой ответ адреса без кода — пропуск (NOT_ABI /
    // DECIMALS), значение — значение.
    let rev = serde_json::json!({"jsonrpc": "2.0", "id": 1,
        "error": {"code": 3, "message": "execution reverted: Unexpected error", "data": UNEXPECTED}});
    let skip = token_answer::<IERC20::balanceOfCall>(node_answer(&rev), REVERTED, NOT_ABI);
    assert_eq!(skip.unwrap().unwrap_err().why, REVERTED);
    let skip = token_answer::<IERC20::decimalsCall>(node_answer(&rev), DECIMALS, DECIMALS);
    assert_eq!(skip.unwrap().unwrap_err().why, DECIMALS);
    let empty = token_answer::<IERC20::balanceOfCall>(Ok(Bytes::new()), REVERTED, NOT_ABI);
    assert_eq!(empty.unwrap().unwrap_err().why, NOT_ABI);
    let empty = token_answer::<IERC20::decimalsCall>(Ok(Bytes::new()), DECIMALS, DECIMALS);
    assert_eq!(empty.unwrap().unwrap_err().why, DECIMALS);
    let ok = token_answer::<IERC20::balanceOfCall>(Ok(usdt.clone()), REVERTED, NOT_ABI);
    assert_eq!(
        ok.unwrap().unwrap(),
        call::decode::<IERC20::balanceOfCall>(&usdt).unwrap()
    );

    // Ревью этапа 4: сбой УЗЛА — ошибка всего чтения балансов, не пропуск токена: HTTP 429 и 400 (тексты — журнал живого
    // запуска, tests/bsc_dex_multicall_failover.rs), JSON-RPC −32000 «header not found» (geth: блока нет у узла) и
    // −32005 «limit exceeded» (лимит провайдера при HTTP 200; tests/bsc_dex_receipts_pipe.rs), result не hex.
    let node_fails = [
        Err(from_http(429, SOURCE, "")),
        Err(from_http(400, SOURCE, "")),
        node_answer(&serde_json::json!({"jsonrpc": "2.0", "id": 1,
            "error": {"code": -32000, "message": "header not found"}})),
        node_answer(&serde_json::json!({"jsonrpc": "2.0", "id": 1,
            "error": {"code": -32005, "message": "limit exceeded"}})),
        node_answer(&serde_json::json!({"jsonrpc": "2.0", "id": 1, "result": 7})),
    ];
    for answer in node_fails {
        let e = answer.as_ref().unwrap_err().message.clone();
        assert!(
            token_answer::<IERC20::balanceOfCall>(answer.clone(), REVERTED, NOT_ABI).is_err(),
            "balanceOf: {e}"
        );
        assert!(
            token_answer::<IERC20::decimalsCall>(answer, DECIMALS, DECIMALS).is_err(),
            "decimals: {e}"
        );
    }
}

#[test]
#[ignore = "нет записи: tools/bsc_record/balances_skip.py (tests/data/balances_skip/record.json)"]
fn live_record() {
    let rec: Value = serde_json::from_str(&std::fs::read_to_string(RECORD).unwrap()).unwrap();
    let tokens = rec["tokens"].as_array().unwrap();
    let name = |i: usize| tokens[i]["name"].as_str().unwrap().to_string();
    let code = |i: usize| tokens[i]["code_len"].as_u64().unwrap();
    // aggregate3 как у бота: пропуск по токену, причина по факту ответа.
    let bytes = node_answer(&rec["aggregate3"]["response"]).unwrap();
    let raw = decode(&bytes, tokens.len() + 1).unwrap();
    let flags: Vec<Option<bool>> = raw
        .iter()
        .skip(1)
        .map(|r| r.as_ref().ok().map(|b| b.is_empty()))
        .collect();
    let (_, got) = units(raw).unwrap();
    let mut seen = (false, false);
    for (i, (r, f)) in got.iter().zip(flags).enumerate() {
        match f {
            None => {
                assert_eq!(r.as_ref().unwrap_err().why, REVERTED, "{}", name(i));
                seen.0 = true;
            }
            Some(true) => {
                assert_eq!(r.as_ref().unwrap_err().why, NOT_ABI, "{}", name(i));
                seen.1 = true;
            }
            Some(false) => assert!(r.is_ok(), "{}", name(i)),
        }
        if code(i) == 0 {
            assert_eq!(r.as_ref().unwrap_err().why, NOT_ABI, "{} без кода", name(i));
        }
    }
    assert!(
        seen.0 && seen.1,
        "в записи есть и откат balanceOf, и пустой ответ"
    );
    assert!(got[0].is_ok(), "контроль {} читается", name(0));
    // Газ откатился — ошибка всего вызова.
    let bytes = node_answer(&rec["aggregate3_gas_fail"]["response"]).unwrap();
    assert!(units(decode(&bytes, tokens.len() + 1).unwrap()).is_err());
    // decimals(): TRBOLD и SENSO — отказ, ASTRADAOOLD — пусто (нет кода); всё — ошибка токена, контроль читается.
    for (i, t) in tokens.iter().enumerate() {
        let single = &rec["single"][t["address"].as_str().unwrap()];
        let dec = token_answer::<IERC20::decimalsCall>(
            node_answer(&single["decimals"]),
            DECIMALS,
            DECIMALS,
        )
        .expect("ответ узла — не сбой узла");
        match name(i).as_str() {
            "TRBOLD" | "SENSO" | "ASTRADAOOLD" | "MULTICALL3_PROBE" => {
                assert_eq!(dec.unwrap_err().why, DECIMALS, "{}", name(i))
            }
            _ if i == 0 => assert!(dec.is_ok(), "контроль {}", name(i)),
            _ => {}
        }
        let bal = token_answer::<IERC20::balanceOfCall>(
            node_answer(&single["balanceOf"]),
            REVERTED,
            NOT_ABI,
        );
        assert!(bal.is_ok(), "{}: ответ узла — не сбой узла", name(i));
    }
}
