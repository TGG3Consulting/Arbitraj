//! Файл: venues/bsc_dex/pools/plugin_swap_fee_tests.rs
//! Что делает: решение 593 — чтение пула Thirdfy целиком (base_plugin_v1::check) по записи узла: локальный узел отдаёт
//! записанный ответ на точно такой же запрос, на прочие — ошибку. Проверяется комиссия обоих видов, число запросов и
//! отказ с причиной, когда узел не знает eth_simulateV1.
//! Кто вызывает: cargo test. От чего зависит: tests/data/algebra_plugin_fee_2026-12-23/base_thirdfy_reads.json
//! (scripts/record_plugin_swap_fee.py), config/first_run_dex.json. Настройки: нет.

use std::sync::{Arc, Mutex};

use alloy_primitives::{Address, U512};
use axum::{Json, Router, routing::post};
use serde_json::{Value, json, value::to_raw_value};

use super::super::super::hashflow::recovery_tests::{directory, parts};
use super::super::super::parts::Parts;
use super::super::{base_plugin_v1, families};
use super::parse;
use crate::gateway::errors::GatewayResult;
use crate::settings::scope::Scope;

const OLD: &str = "algebra_integral_base_plugin_v1";
const NEW: &str = "algebra_integral_base_plugin_v1_2";

fn book() -> Value {
    serde_json::from_str(include_str!(
        "../../../../tests/data/algebra_plugin_fee_2026-12-23/base_thirdfy_reads.json"
    ))
    .unwrap()
}

/// Локальный узел по записи. `blind` — узел без eth_simulateV1. Возвращает окружение и журнал запросов.
async fn node(tag: &str, blind: bool) -> (Parts, Arc<Mutex<Vec<String>>>) {
    let p = parts(&directory(tag, 8453), 8453, Address::ZERO).await;
    let socket = tokio::net::TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
    let endpoint = format!("http://{}/", socket.local_addr().unwrap());
    let rows = Arc::new(book()["rpc"].as_array().unwrap().clone());
    let log = Arc::new(Mutex::new(Vec::new()));
    let seen = log.clone();
    let handler = move |Json(body): Json<Value>| {
        let (rows, seen) = (rows.clone(), seen.clone());
        async move {
            let one = |q: &Value| {
                let method = q["method"].as_str().unwrap();
                seen.lock().unwrap().push(method.to_string());
                let error = |code: i64, text: &str| json!({"jsonrpc":"2.0","id":q["id"],"error":{"code":code,"message":text}});
                if method == "eth_chainId" {
                    return json!({"jsonrpc":"2.0","id":q["id"],"result":"0x2105"});
                }
                if blind && method == "eth_simulateV1" {
                    return error(-32601, "the method eth_simulateV1 does not exist/is not available");
                }
                match rows.iter().find(|r| r["method"] == q["method"] && r["params"] == q["params"]) {
                    Some(r) => json!({"jsonrpc":"2.0","id":q["id"],"result":r["result"]}),
                    None => error(-32000, &format!("нет в записи: {method} {}", q["params"])),
                }
            };
            Json(match &body {
                Value::Array(list) => Value::Array(list.iter().map(one).collect()),
                single => one(single),
            })
        }
    };
    let srv = Router::new().route("/", post(handler));
    tokio::spawn(async move { axum::serve(socket, srv).await.unwrap() });
    let venue = Scope::Venue("base_dex".into());
    let mut set = vec![
        ("dex.chain".to_string(), venue.clone(), json!("base")),
        ("dex.evm_chain_id".into(), venue.clone(), json!(8453)),
        ("bsc.node_http_url".into(), venue.clone(), json!(endpoint)),
        ("bsc.node_http_rps".into(), venue, json!(1000)),
        ("http.timeout_ms".into(), Scope::Global, json!(3000)),
        ("http.body_idle_ms".into(), Scope::Global, json!(5000)),
        ("http.total_ms".into(), Scope::Global, json!(8000)),
        ("http.max_body_bytes".into(), Scope::Global, json!(2_000_000)),
    ];
    let all: Vec<Value> =
        serde_json::from_str(include_str!("../../../../config/first_run_dex.json")).unwrap();
    let profile = all.iter().find(|r| r["id"] == "thirdfy").unwrap()["settings"].as_object().unwrap();
    assert_eq!(profile["dex.kind"], NEW);
    for (k, v) in profile {
        set.push((k.clone(), Scope::Dex("thirdfy".into()), v.clone()));
    }
    for (k, scope, v) in set {
        p.ctx.settings.set(&k, scope, Some(v), "тест").await.unwrap();
    }
    (p, log)
}

async fn fee(p: &Parts, kind: &str, pool: &Value) -> GatewayResult<u16> {
    let f = families::make("thirdfy", kind).unwrap();
    let pool: Address = serde_json::from_value(pool["pool"].clone()).unwrap();
    base_plugin_v1::check(&p.ctx, f, pool, &book()["selector"]).await
}

/// Выход малого обмена token0 → token1 в текущем диапазоне (SqrtPriceMath, округления V3).
fn out(pool: &Value, fee: u16) -> U512 {
    let num = |v: &Value| v.as_str().unwrap().parse::<U512>().unwrap();
    let (price, liq) = (num(&pool["price"]), num(&pool["liquidity"]));
    let net = num(&pool["quote"]["amount"]) * U512::from(1_000_000 - u32::from(fee)) / U512::from(1_000_000u32);
    let top = liq << 96usize;
    let next = (top * price).div_ceil(top + net * price);
    (liq * (price - next)) >> 96usize
}

/// Новый вид берёт комиссию обмена (выход = VirtualQuoter до единицы у всех трёх пулов), прежний — fee(), как раньше;
/// запросов у нового на один меньше, кругов столько же.
#[tokio::test]
async fn swap_fee_matches_the_quoter_and_costs_no_extra_call() {
    let (p, log) = node("plugin-swap-fee", false).await;
    let pools = book()["pools"].as_array().unwrap().clone();
    assert_eq!(pools.len(), 3);
    let needed = |kind| families::required(&p.ctx, families::make("thirdfy", kind).unwrap());
    assert_eq!(needed(NEW), needed(OLD));
    // Код фабрик читается один раз на блок (solidly_classic_factory CACHE) — до счёта запросов.
    fee(&p, OLD, &pools[0]).await.unwrap();
    let mut differ = 0;
    for pool in &pools {
        log.lock().unwrap().clear();
        let swap = fee(&p, NEW, pool).await.unwrap();
        let new_calls = std::mem::take(&mut *log.lock().unwrap());
        let view = fee(&p, OLD, pool).await.unwrap();
        let old_calls = std::mem::take(&mut *log.lock().unwrap());
        assert_eq!(new_calls.len() + 1, old_calls.len(), "{new_calls:?} / {old_calls:?}");
        assert_eq!(new_calls.iter().filter(|m| *m == "eth_simulateV1").count(), 1);
        assert!(!old_calls.iter().any(|m| m == "eth_simulateV1"));
        assert_eq!(u64::from(view), pool["fee_view"].as_u64().unwrap());
        assert_eq!(out(pool, swap).to_string(), pool["quote"]["out"].as_str().unwrap());
        if swap != view {
            differ += 1;
            assert_ne!(out(pool, view), out(pool, swap));
        }
    }
    assert_eq!(differ, 1);
}

/// Узел без eth_simulateV1: пул не котируется с понятной причиной, тихой замены на fee() нет; прежний вид работает.
#[tokio::test]
async fn node_without_simulation_refuses_with_the_reason() {
    let (p, _) = node("plugin-swap-fee-blind", true).await;
    let pool = &book()["pools"][2];
    let err = fee(&p, NEW, pool).await.unwrap_err();
    assert!(err.message.contains("проба beforeSwap: узел не ответил на eth_simulateV1"), "{}", err.message);
    assert!(fee(&p, OLD, pool).await.is_ok());
}

/// Разбор записанного ответа: чужой блок, откат, чужой селектор — отказ; ненулевой overrideFee важнее lastFee.
#[test]
fn malformed_probe_is_refused() {
    let data = book();
    let row = data["rpc"].as_array().unwrap().iter().rfind(|r| r["method"] == "eth_simulateV1").unwrap();
    let run = |v: &Value| parse(&data["selector"], &to_raw_value(v).unwrap());
    let good = run(&row["result"]).unwrap();
    assert_eq!(good.view, good.projected);
    assert_eq!(good.swap, 14902);
    let mut other = row["result"].clone();
    other[0]["parentHash"] = json!(alloy_primitives::B256::ZERO);
    assert!(run(&other).unwrap_err().contains("другом блоке"));
    let mut failed = row["result"].clone();
    failed[0]["calls"][2]["status"] = json!("0x0");
    assert!(run(&failed).unwrap_err().contains("откатился"));
    let answer = row["result"][0]["calls"][2]["returnData"].as_str().unwrap();
    let mut selector = row["result"].clone();
    selector[0]["calls"][2]["returnData"] = json!(format!("0xffffffff{}", &answer[10..]));
    assert!(run(&selector).unwrap_err().contains("селектор"));
    let mut fixed = row["result"].clone();
    fixed[0]["calls"][2]["returnData"] = json!(format!("{}{:064x}{}", &answer[..66], 777, &answer[130..]));
    assert_eq!(run(&fixed).unwrap().swap, 777);
    assert!(run(&json!([])).is_err());
}
