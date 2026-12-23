//! Файл: tests/v4native_node/mod.rs
//! Что делает: решение 584 (Д4) — локальный узел тестов нативного пути: отвечает eth_getCode и eth_getStorageAt тем, что
//! положено по адресу (коды из сети — tests/data/v4native_codes_2026-12-23, артефакты contracts/out/v7, слоты
//! конструктора), и помнит каждый запрос — тест считает запросы перед ордером. Логика бота не подменяется.
//! Кто вызывает: tests/v4native_584_open.rs, tests/v4native_584_warm.rs.
//! От чего зависит: tokio, serde_json, route_common (вызывающий).
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use alloy_primitives::{Address, B256, Bytes, U256};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;

#[derive(Default)]
struct State {
    code: HashMap<Address, Bytes>,
    slot: HashMap<(Address, U256), B256>,
    down: bool,
    seen: Vec<String>,
}

/// Узел: адрес и состояние. Клон — тот же узел.
#[derive(Clone)]
pub struct Node {
    pub url: String,
    state: Arc<Mutex<State>>,
}

impl Node {
    pub async fn start() -> Node {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let node = Node { url: format!("http://{}", l.local_addr().unwrap()), state: Arc::default() };
        let me = node.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let me = me.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 64 * 1024];
                    let k = s.read(&mut buf).await.unwrap_or(0);
                    let text = String::from_utf8_lossy(&buf[..k]).to_string();
                    let v: Value = serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap_or("")).unwrap_or(Value::Null);
                    let mut reply = me.answer(&v);
                    reply["id"] = v["id"].clone();
                    let body = reply.to_string();
                    let head = format!(
                        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                        body.len()
                    );
                    let _ = s.write_all((head + &body).as_bytes()).await;
                });
            }
        });
        node
    }

    fn answer(&self, v: &Value) -> Value {
        let mut st = self.state.lock().unwrap();
        let at: Address = v["params"][0].as_str().unwrap_or_default().parse().unwrap_or_default();
        st.seen.push(format!("{} {at:#x}", v["method"].as_str().unwrap_or("?")));
        if st.down {
            return json!({"jsonrpc": "2.0", "error": {"code": -32000, "message": "node is down"}});
        }
        let out = match v["method"].as_str() {
            Some("eth_getCode") => json!(st.code.get(&at).cloned().unwrap_or_default()),
            Some("eth_getStorageAt") => {
                let slot: B256 = serde_json::from_value(v["params"][1].clone()).unwrap();
                json!(st.slot.get(&(at, slot.into())).copied().unwrap_or_default())
            }
            _ => return json!({"jsonrpc": "2.0", "error": {"code": -32601, "message": "method not found"}}),
        };
        json!({"jsonrpc": "2.0", "result": out})
    }

    pub fn code(&self, at: Address, code: Bytes) {
        self.state.lock().unwrap().code.insert(at, code);
    }

    pub fn slot(&self, at: Address, slot: u8, word: Address) {
        self.state.lock().unwrap().slot.insert((at, U256::from(slot)), word.into_word());
    }

    pub fn down(&self, down: bool) {
        self.state.lock().unwrap().down = down;
    }

    /// Запросы с прошлого вызова (и забывает их).
    pub fn taken(&self) -> Vec<String> {
        std::mem::take(&mut self.state.lock().unwrap().seen)
    }

    /// Настройки узла и HTTP окружения — на этот узел.
    pub async fn attach(&self, ctx: &Ctx) {
        for (k, x) in [
            ("bsc.node_http_url", json!(self.url)),
            ("bsc.node_http_rps", json!(100)),
            ("http.timeout_ms", json!(5000)),
            ("http.body_idle_ms", json!(5000)),
            ("http.total_ms", json!(10000)),
            ("http.max_body_bytes", json!(1_000_000)),
        ] {
            ctx.settings.set(k, Scope::Global, Some(x), "тест").await.unwrap();
        }
    }
}

/// Код из сети BSC (tests/data/v4native_codes_2026-12-23/bsc).
pub fn net_code(name: &str) -> Bytes {
    let p = format!("tests/data/v4native_codes_2026-12-23/bsc/{name}.runtime.hex");
    std::fs::read_to_string(p).unwrap().trim().parse().unwrap()
}
