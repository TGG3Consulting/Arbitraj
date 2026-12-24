//! Файл: tests/nocex_579_heads_common/mod.rs
//! Что делает: узел с записанными номерами и блоками Ethereum (tests/data/nocex_579_heads_2026-12-24) и площадка eth_dex,
//! настроенная на него. Узел отдаёт следующий номер, пока тест разрешает (`allow`), дальше повторяет последний.
//! Кто вызывает: tests/nocex_579_heads_record.rs.
//! От чего зависит: tests/route_common (ctx), axum, arb::venues::bsc_dex::parts.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use axum::{Json, Router, routing::post};
use serde_json::{Value, json};

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;

use crate::route_common;

/// Период опроса номера в тесте, мс (в записи — 12 000).
pub const POLL_MS: u64 = 100;

/// Узел записи: номера по порядку, но не дальше `upto`; счёт опросов и прочие методы.
#[derive(Clone)]
pub struct Node {
    pub rec: Arc<Value>,
    pub asked: Arc<AtomicUsize>,
    at: Arc<AtomicUsize>,
    upto: Arc<AtomicUsize>,
    pub other: Arc<Mutex<Vec<String>>>,
}

/// Число из «0x…».
pub fn hex(v: &Value) -> u64 {
    u64::from_str_radix(v.as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}

impl Node {
    /// Номера записи в порядке опроса.
    pub fn numbers(&self) -> Vec<u64> {
        self.rec["eth_blockNumber"].as_array().unwrap().iter().map(hex).collect()
    }

    /// Разрешить ещё `n` ответов записи.
    pub fn allow(&self, n: usize) {
        let last = self.numbers().len() - 1;
        let to = (self.upto.load(Ordering::SeqCst) + n).min(last);
        self.upto.store(to, Ordering::SeqCst);
    }

    /// Ответ на один запрос. Ошибок нет: метода нет в записи — ошибка JSON-RPC, метод запомнен.
    fn answer(&self, b: &Value) -> Value {
        let ok = |r: &Value| json!({"jsonrpc": "2.0", "id": b["id"], "result": r});
        match b["method"].as_str().unwrap_or_default() {
            "eth_chainId" => ok(&self.rec["eth_chainId"]),
            "eth_blockNumber" => {
                self.asked.fetch_add(1, Ordering::SeqCst);
                let i = self.at.load(Ordering::SeqCst);
                if i < self.upto.load(Ordering::SeqCst) {
                    self.at.store(i + 1, Ordering::SeqCst);
                }
                ok(&self.rec["eth_blockNumber"][i])
            }
            "eth_getBlockByNumber" => ok(&self.rec["eth_getBlockByNumber"][b["params"][0].as_str().unwrap()]),
            m => {
                self.other.lock().unwrap().push(m.to_string());
                json!({"jsonrpc": "2.0", "id": b["id"], "error": {"code": -32601, "message": "method not found"}})
            }
        }
    }
}

/// Узел записи и площадка eth_dex с ним. Ошибок нет (паника теста).
pub async fn start() -> (Node, Parts) {
    let raw = std::fs::read_to_string("tests/data/nocex_579_heads_2026-12-24/heads.json").unwrap();
    let node = Node {
        rec: Arc::new(serde_json::from_str(&raw).unwrap()),
        asked: Default::default(),
        at: Default::default(),
        upto: Default::default(),
        other: Default::default(),
    };
    let n = node.clone();
    let reply = move |Json(b): Json<Value>| {
        let a = n.answer(&b);
        async move { Json(a) }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
    let p = Parts::new(route_common::ctx().await.for_place("eth_dex"));
    let own = Scope::Venue("eth_dex".into());
    for (name, scope, v) in [
        ("http.timeout_ms", Scope::Global, json!(5000)),
        ("http.body_idle_ms", Scope::Global, json!(5000)),
        ("http.total_ms", Scope::Global, json!(10_000)),
        ("http.max_body_bytes", Scope::Global, json!(1_000_000)),
        ("venue.enabled", own.clone(), json!(true)),
        ("venue.quote_asset", own.clone(), json!("USDT")),
        ("dex.chain", own.clone(), json!("ethereum")),
        ("dex.evm_chain_id", own.clone(), json!(1)),
        ("dex.gas_ticker", own.clone(), json!("ETH")),
        ("dex.pools_per_sub", own.clone(), json!(50)),
        ("bsc.node_http_rps", own.clone(), json!(100)),
        ("bsc.blocks_poll_ms", own.clone(), json!(POLL_MS)),
        ("feed.stale_after_ms", own.clone(), json!(60_000)),
        // Узел-петля требует порог возраста блока (node/head_age.rs); блоки записи старые — порог 10 лет.
        ("feed.max_block_age_ms", own.clone(), json!(315_360_000_000u64)),
        ("bsc.node_http_url", own.clone(), json!(url)),
    ] {
        p.ctx.settings.set(name, scope, Some(v), "тест").await.unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    (node, p)
}
