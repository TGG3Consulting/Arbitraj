//! Файл: tests/cash_637_common/mod.rs
//! Что делает: площадка bsc_dex с кассой DEX ↔ DEX (place_cash.rs run) и узел-петля для тестов решения 637. Остатки —
//! записанные ответы balanceOf USDT BSC (tests/data/executor_v5_bsc_live_2026-11-23), узел отдаёт их ответом aggregate3 о
//! любой монете; сбой — ошибка JSON-RPC. Ключ — тестовый вектор Hardhat Network, счёт #0.
//! Касса и ждущие переводы — одни на процесс и площадку: в файле теста один тест.
//! Кто вызывает: tests/cash_reread_637.rs, tests/cash_batches_637.rs.
//! От чего зависит: tests/route_common (ctx), arb::venues::bsc_dex::{parts, place_cash, resubscribe, node}, axum.
#![allow(dead_code)]

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256, address, hex};
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};
use tokio::sync::Notify;
use zeroize::Zeroizing;

use arb::core::types::Asset;
use arb::secrets::crypto::KdfParams;
use arb::settings::accounts::ROW_DEX_DEX;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::{node::multicall::IMulticall3, parts::Parts, place_cash, resubscribe::Subs};

use crate::route_common;

const KEY: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
pub const OWNER: Address = address!("0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266");
pub const USDT: Address = address!("0x55d398326f99059ff775485246999027b3197955");
/// Время, за которое лишний запрос дошёл бы до узла.
pub const QUIET: Duration = Duration::from_millis(300);
pub const MC: &str = "0xca11bde05977b3631167028862be2a173976ca11";

/// Узел: что отвечает balanceOf сейчас, о каких монетах спросили (пачка — одна запись), «упасть один раз», «держать
/// ответ», монеты, чья пачка падает всегда, и монеты, чей вызов откатывается.
#[derive(Clone, Default)]
pub struct Node {
    units: Arc<Mutex<Bytes>>,
    asks: Arc<Mutex<Vec<Vec<Address>>>>,
    pub fail: Arc<AtomicBool>,
    pub hold: Arc<AtomicBool>,
    pub go: Arc<Notify>,
    pub bad: Arc<Mutex<HashSet<Address>>>,
    pub revert: Arc<Mutex<HashSet<Address>>>,
}

impl Node {
    pub fn set(&self, units: &Bytes) {
        *self.units.lock().unwrap() = units.clone();
    }
    /// Сколько пачек спросили.
    pub fn asked(&self) -> usize {
        self.asks.lock().unwrap().len()
    }
    /// Монеты пачек, начиная с `n`.
    pub fn after(&self, n: usize) -> Vec<Vec<Address>> {
        self.asks.lock().unwrap()[n..].to_vec()
    }

    /// Ответ пачки: остаток — на миг запроса.
    async fn answer(self, b: Value) -> Json<Value> {
        assert_eq!(b["method"], "eth_call", "{b}");
        let input = hex::decode(b["params"][0]["input"].as_str().unwrap()).unwrap();
        let coins: Vec<Address> = IMulticall3::aggregate3Call::abi_decode(&input).unwrap().calls.iter().map(|c| c.target).collect();
        let units = self.units.lock().unwrap().clone();
        self.asks.lock().unwrap().push(coins.clone());
        if self.hold.swap(false, Ordering::SeqCst) {
            self.go.notified().await;
        }
        let bad = coins.iter().any(|c| self.bad.lock().unwrap().contains(c));
        if self.fail.swap(false, Ordering::SeqCst) || bad {
            return Json(json!({"jsonrpc": "2.0", "id": b["id"], "error": {"code": -32000, "message": "header not found"}}));
        }
        let one = |c: &Address| match self.revert.lock().unwrap().contains(c) {
            true => IMulticall3::Result { success: false, returnData: Bytes::new() },
            false => IMulticall3::Result { success: true, returnData: units.clone() },
        };
        let out = IMulticall3::aggregate3Call::abi_encode_returns(&coins.iter().map(one).collect::<Vec<_>>());
        Json(json!({"jsonrpc": "2.0", "id": b["id"], "result": hex::encode_prefixed(out)}))
    }
}

/// Записанные ответы balanceOf USDT: (ноль, 1000 USDT).
pub fn recorded() -> (Bytes, Bytes) {
    let raw = include_str!("../data/executor_v5_bsc_live_2026-11-23/raw_rpc.json");
    let rec: Vec<Value> = serde_json::from_str(raw).unwrap();
    let find = |want: U256| -> Bytes {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_lowercase();
        let ours = |p: &Value| text(&p["to"]) == format!("{USDT:#x}") && text(&p["input"]).starts_with("0x70a08231");
        let all = rec.iter().filter(|e| e["method"] == "eth_call" && ours(&e["params"][0]));
        let mut got = all.filter_map(|e| hex::decode(e["result"].as_str()?).ok());
        got.find(|r| r.len() == 32 && U256::from_be_slice(r) == want).expect("остаток в записи").into()
    };
    (find(U256::ZERO), find(U256::from(1000) * U256::from(10).pow(U256::from(18))))
}

pub async fn set(p: &Parts, name: &str, v: Option<Value>) {
    p.ctx.settings.set(name, Scope::Venue("bsc_dex".into()), v, "тест").await.unwrap_or_else(|e| panic!("{name}: {e}"));
}

/// Площадка bsc_dex с кошельком строки «DEX ↔ DEX», узлом `node`, монетами вселенной `coins` и идущей кассой, пачка —
/// `batch`. Ошибок нет (паника теста).
pub async fn place(node: &Node, coins: &[Address], batch: usize) -> Parts {
    let p = Parts::new(route_common::ctx().await);
    let n = node.clone();
    let reply = move |Json(b): Json<Value>| n.clone().answer(b);
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
    for name in ["http.timeout_ms", "http.body_idle_ms", "http.total_ms", "http.max_body_bytes"] {
        p.ctx.settings.set(name, Scope::Global, Some(json!(60_000)), "тест").await.unwrap();
    }
    for (name, v) in [
        ("bsc.node_http_url", json!(url)),
        ("dex.multicall3", json!(MC)),
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.universe_batch", json!(batch)),
        ("dex_dex.universe_rps", json!(1000)),
    ] {
        set(&p, name, Some(v)).await;
    }
    let (kdf, pw) = (KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 }, Zeroizing::new("pw".to_string()));
    p.ctx.vault.create(pw.clone(), kdf).await.unwrap();
    p.ctx.vault.change(pw, "wallet.test.key", Some(Zeroizing::new(KEY.into())), kdf).await.unwrap();
    let a = p.ctx.settings.accounts();
    a.add("w1", "касса", "wallet.test.key", "bsc_dex", "тест").await.unwrap();
    a.map_set(ROW_DEX_DEX, Some("w1"), "тест").await.unwrap();
    let coin = |c: &Address| Asset { chain: None, ticker: format!("{c:#x}"), contract: Some(*c) };
    p.universe().tokens.sync(None, &coins.iter().map(coin).collect::<Vec<_>>());
    tokio::spawn(place_cash::run(p.clone(), p.universe(), Subs::default()));
    tokio::time::sleep(Duration::from_millis(50)).await; // задача подписалась на голову
    p
}

/// Ждёт, пока `ok` не станет верным (до 5 с). Ошибок нет (паника теста).
pub async fn until(what: &str, ok: impl Fn() -> bool) {
    let wait = async {
        while !ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), wait).await.unwrap_or_else(|_| panic!("не дождались: {what}"));
}
