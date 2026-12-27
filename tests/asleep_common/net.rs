//! Файл: tests/asleep_common/net.rs
//! Что делает: узел тестов решения 694, HTTP и WebSocket. eth_call отвечает из книги записи (нет в книге — откат и отметка missing);
//! WebSocket — net/ws.rs. Помнит, что и когда спросили.
//! Кто вызывает: tests/asleep_common/mod.rs. От чего зависит: axum, alloy.
#![allow(dead_code)]

mod ws;

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use alloy::sol_types::SolCall;
use alloy_primitives::Bytes;
use axum::extract::State;
use axum::{Json, Router, routing::get};
use serde_json::{Value, json};
use tokio::sync::broadcast;

/// Multicall3 — один адрес во всех сетях (mds1/multicall).
pub const MC: &str = "0xcA11bde05977b3631167028862bE2a173976CA11";

alloy::sol! {
    struct Call3 { address target; bool allowFailure; bytes callData; }
    struct Ret { bool success; bytes returnData; }
    function aggregate3(Call3[] calls) external payable returns (Ret[] memory returnData);
}

/// Один eth_call: когда, на каком блоке, сколько вызовов внутри.
#[derive(Debug, Clone, Copy)]
pub struct Ask {
    pub at: Instant,
    pub block: u64,
    pub calls: usize,
}

#[derive(Clone)]
pub struct Net {
    pub http: String,
    pub ws: String,
    x: Arc<Inner>,
}

struct Inner {
    book: Mutex<HashMap<String, Option<String>>>,
    asked: Mutex<Vec<Ask>>,
    missing: Mutex<Vec<String>>,
    /// Стольким следующим eth_call узел откажет.
    refuse: AtomicUsize,
    delay_ms: AtomicU64,
    head: AtomicU64,
    push: broadcast::Sender<Option<Value>>,
    subs: AtomicUsize,
}

impl Net {
    pub async fn start(book: HashMap<String, Option<String>>) -> Net {
        let x = Arc::new(Inner {
            book: Mutex::new(book),
            asked: Default::default(),
            missing: Default::default(),
            refuse: Default::default(),
            delay_ms: Default::default(),
            head: Default::default(),
            push: broadcast::channel(64).0,
            subs: Default::default(),
        });
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let at = socket.local_addr().unwrap();
        let app = Router::new().route("/", get(ws::upgrade).post(answer)).with_state(x.clone());
        tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        Net { http: format!("http://{at}"), ws: format!("ws://{at}"), x }
    }

    pub fn head(&self, n: u64) {
        self.x.head.store(n, Ordering::SeqCst);
    }

    /// Новый ответ на вызов.
    pub fn put(&self, key: String, answer: Option<String>) {
        self.x.book.lock().unwrap().insert(key, answer);
    }

    pub fn refuse(&self, n: usize) {
        self.x.refuse.store(n, Ordering::SeqCst);
    }

    pub fn delay(&self, ms: u64) {
        self.x.delay_ms.store(ms, Ordering::SeqCst);
    }

    /// Что спросили с прошлого раза.
    pub fn asked(&self) -> Vec<Ask> {
        std::mem::take(&mut *self.x.asked.lock().unwrap())
    }

    /// Вызовы, которых в записи нет.
    pub fn missing(&self) -> Vec<String> {
        self.x.missing.lock().unwrap().clone()
    }

    /// Лог — всем подпискам, чьему фильтру он подходит.
    pub fn log(&self, v: Value) {
        self.x.push.send(Some(v)).unwrap();
    }

    /// Обрыв всех соединений WebSocket.
    pub fn drop_ws(&self) {
        self.x.push.send(None).unwrap();
    }
}

impl Inner {
    fn call(&self, to: &str, input: &str) -> Ret {
        let key = format!("{}:{}", to.to_lowercase(), input.to_lowercase());
        let got = self.book.lock().unwrap().get(&key).cloned();
        if got.is_none() {
            self.missing.lock().unwrap().push(key);
        }
        let got = got.flatten();
        Ret { success: got.is_some(), returnData: got.as_deref().unwrap_or("0x").parse().unwrap() }
    }

    /// Ответ на один вопрос JSON-RPC.
    fn reply(&self, ask: &Value) -> Value {
        let ok = |r: Value| json!({"jsonrpc": "2.0", "id": ask["id"], "result": r});
        match ask["method"].as_str().unwrap() {
            "eth_chainId" => return ok(json!("0x38")),
            "eth_blockNumber" => return ok(json!(format!("{:#x}", self.head.load(Ordering::SeqCst)))),
            "eth_call" => {}
            _ => return json!({"jsonrpc": "2.0", "id": ask["id"], "error": {"code": -32601, "message": "method not found"}}),
        }
        let (tx, tag) = (&ask["params"][0], ask["params"][1].as_str().unwrap());
        let to = tx["to"].as_str().unwrap();
        let input = tx.get("input").or(tx.get("data")).unwrap().as_str().unwrap();
        let many = to.eq_ignore_ascii_case(MC) && input.starts_with("0x82ad56cb");
        let calls = match many {
            true => aggregate3Call::abi_decode(&input.parse::<Bytes>().unwrap()).unwrap().calls,
            false => Vec::new(),
        };
        let block = u64::from_str_radix(tag.trim_start_matches("0x"), 16).unwrap();
        self.asked.lock().unwrap().push(Ask { at: Instant::now(), block, calls: calls.len().max(1) });
        let refused = self.refuse.fetch_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1)).is_ok();
        if refused {
            return json!({"jsonrpc": "2.0", "id": ask["id"], "error": {"code": -32603, "message": "internal error"}});
        }
        if many {
            let out: Vec<Ret> = calls.iter().map(|c| self.call(&format!("{:#x}", c.target), &c.callData.to_string())).collect();
            return ok(json!(Bytes::from(aggregate3Call::abi_encode_returns(&out))));
        }
        let r = self.call(to, input);
        match r.success {
            true => ok(json!(r.returnData)),
            false => json!({"jsonrpc": "2.0", "id": ask["id"], "error": {"code": 3, "message": "execution reverted", "data": "0x"}}),
        }
    }
}

async fn answer(State(x): State<Arc<Inner>>, body: String) -> Json<Value> {
    let ask: Value = serde_json::from_str(&body).unwrap();
    tokio::time::sleep(Duration::from_millis(x.delay_ms.load(Ordering::SeqCst))).await;
    Json(match ask.as_array() {
        Some(list) => list.iter().map(|a| x.reply(a)).collect(),
        None => x.reply(&ask),
    })
}
