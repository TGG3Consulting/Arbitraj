//! Файл: tests/universe_attach_common/mod.rs
//! Что делает: площадка eth_dex без бирж на узле записи бота 24.12 (tests/data/nocex_579_t6_2026-12-24/attach.json —
//! factory, token0, token1, getPair, decimals, symbol 46 пар Uniswap V2 Ethereum, блок 26700405) и сеанс её вселенной:
//! пары подключает настоящий pools/universe_attach.rs attach, состояния пар — той же записи (pools.json), настройки —
//! tests/data/rec579/scenario.json и фоновый граф. Условное: итоги проверок трёх пулов круга USDT–WETH–USDC.
//! Кто вызывает: tests/universe_attach_638.rs, tests/cycle_rates_638.rs.
//! От чего зависит: tests/route_common (подключает вызывающий), axum, arb::venues::bsc_dex::{parts, pools}.
#![allow(dead_code)]

use std::sync::Arc;
use std::sync::atomic::Ordering;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256, address, hex};
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use arb::core::types::{PoolRef, PoolState, VenueId};
use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::multicall::IMulticall3;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::parts_universe::Universe;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::universe_attach::{Sink, attach};
use arb::venues::bsc_dex::pools::universe_pools;
use arb::venues::bsc_dex::pools::universe_store::{SRC_ENUM, UniPool};
use arb::venues::bsc_dex::tokens_universe;

use crate::route_common::{base, clean_taxes, ctx};

const DIR: &str = "tests/data/nocex_579_t6_2026-12-24";
/// Пары круга USDT–WETH–USDC.
pub const CIRCLE: [Address; 3] = [
    address!("0x0d4a11d5eeaac28ec3f61d100daf4d40471f1852"),
    address!("0xb4e16d0168e52d35cacd2c6185b44281ec28c9dc"),
    address!("0x3041cbd36888becc7bbcbc0045e3b1f144466f5f"),
];

fn read(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn at(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

/// Ответ узла записи; вопроса нет в записи — ошибка JSON-RPC (в пачке — откат вызова).
fn answer(rec: &Value, b: &Value) -> Value {
    let one = |to: &str, data: &str| rec["answers"][format!("{to}:{data}").to_lowercase()].as_str();
    let got = match b["method"].as_str().unwrap_or_default() {
        "eth_chainId" => Some(json!("0x1")),
        "eth_blockNumber" => Some(json!(format!("{:#x}", rec["block"].as_u64().unwrap()))),
        "eth_call" => {
            let (to, input) = (b["params"][0]["to"].as_str().unwrap(), b["params"][0]["input"].as_str().unwrap());
            match IMulticall3::aggregate3Call::abi_decode(&hex::decode(input).unwrap()) {
                Err(_) => one(to, input).map(|r| json!(r)),
                Ok(pack) => {
                    let ret = |c: &IMulticall3::Call3| {
                        let r = one(&format!("{:#x}", c.target), &c.callData.to_string());
                        IMulticall3::Result { success: r.is_some(), returnData: r.unwrap_or("0x").parse().unwrap() }
                    };
                    let all: Vec<_> = pack.calls.iter().map(ret).collect();
                    Some(json!(Bytes::from(IMulticall3::aggregate3Call::abi_encode_returns(&all))))
                }
            }
        }
        _ => None,
    };
    match got {
        Some(r) => json!({"jsonrpc": "2.0", "id": b["id"], "result": r}),
        None => json!({"jsonrpc": "2.0", "id": b["id"], "error": {"code": -32601, "message": "нет в записи"}}),
    }
}

/// Площадка eth_dex без бирж на узле записи, с фоновым графом. Ошибок нет (паника теста).
pub async fn place() -> Parts {
    let p = Parts::new(ctx().await.for_place("eth_dex"));
    let rec = Arc::new(read(&format!("{DIR}/attach.json")));
    let reply = move |Json(b): Json<Value>| {
        let a = answer(&rec, &b);
        async move { Json(a) }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
    let mut all: Vec<(String, Scope, Value)> = Vec::new();
    for k in read("tests/data/rec579/scenario.json")["settings"].as_array().unwrap() {
        let scope = match k["scope"].as_str().unwrap() {
            "global" => Scope::Global,
            "venue" => Scope::Venue("eth_dex".into()),
            dex => Scope::Dex(dex.trim_start_matches("dex:").into()),
        };
        all.push((k["name"].as_str().unwrap().into(), scope, k["value"].clone()));
    }
    for (n, v) in [("bsc.node_http_url", json!(url)), ("dex.graph_background", json!(true))] {
        all.push((n.into(), Scope::Venue("eth_dex".into()), v));
    }
    for (n, scope, v) in all {
        p.ctx.settings.set(&n, scope, Some(v), "тест").await.unwrap_or_else(|e| panic!("{n}: {e}"));
    }
    p
}

/// Запись пар: блок, токены, резервы.
pub fn record() -> Value {
    read(&format!("{DIR}/pools.json"))
}

/// Пары записи строками вселенной, в порядке записи.
pub fn rows(rec: &Value) -> Vec<UniPool> {
    let block = rec["block"].as_u64().unwrap();
    let row = |x: &Value| UniPool {
        family: "uniswap_v2".into(),
        address: at(&x["pool"]),
        token0: at(&x["token0"]),
        token1: at(&x["token1"]),
        source: SRC_ENUM.into(),
        block,
        live: true,
        id: None,
        multi: false,
        cand: None,
    };
    rec["pools"].as_array().unwrap().iter().map(row).collect()
}

/// Сеанс вселенной: её Pools (владелец фонового графа запущен), все пары записи подключены настоящим attach, состояния пар
/// — из записи (слушатель пачки без источника событий их не читает). `anchor` — дозасев до сеанса, как у службы.
pub async fn session(p: &Parts, anchor: bool) -> (Universe, mpsc::Receiver<MarketEvent>) {
    let u = p.universe();
    let rec = record();
    if anchor {
        u.tokens.sync(Some(&p.tokens), &tokens_universe::anchor(&p.ctx));
    }
    for (t, v) in rec["tokens"].as_object().unwrap() {
        u.tokens.remember_decimals(t.parse().unwrap(), v["decimals"].as_u64().unwrap() as u8);
    }
    let (out, events) = mpsc::channel(4096);
    let pools = universe_pools::build(p, &u, out, None);
    let list = rows(&rec);
    let sink = Sink::default();
    let got = attach(&pools, &u, &sink, list.clone()).await.expect("подключение");
    assert_eq!(got, (list.len(), None), "все пары записи проходят проверку");
    for (x, l) in rec["pools"].as_array().unwrap().iter().zip(&list) {
        u.reg.put(entry(x, l));
    }
    for a in CIRCLE {
        u.checks.update_pool(&PoolRef::Contract(a), |f| {
            (f.gas_buy, f.gas_sell) = (Some(120_000), Some(120_000));
            (f.quoter.buy, f.quoter.sell) = (Some(Ok(())), Some(Ok(())));
            f.taxes = Some(clean_taxes());
        });
    }
    u.running.store(true, Ordering::Release);
    (u, events)
}

/// Пара записи в том виде, в каком её подключает вселенная: монета — token0, встречный — token1.
pub fn entry(x: &Value, l: &UniPool) -> Entry {
    let units = |v: &Value| v.as_str().unwrap().parse::<U256>().unwrap();
    let mut e = base("uniswap_v2", Some(3000), l.address, l.token0, l.token1);
    e.pool.venue = VenueId("eth_dex".into());
    e.pool.block = l.block;
    e.pool.state = PoolState::V2 { reserve0: units(&x["reserve0"]), reserve1: units(&x["reserve1"]) };
    e
}
