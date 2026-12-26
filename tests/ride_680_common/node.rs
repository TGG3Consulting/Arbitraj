//! Файл: tests/ride_680_common/node.rs
//! Что делает: локальный узел стенда решения 680: помнит запросы; закрыт — запрос принят, ответа нет, пока не откроют.
//! Цена газа — запись 04.12 (как tests/kept_630_common). Ответы о разрешениях (allowance ERC-20 и Permit2) СОСТАВЛЕНЫ по
//! ABI: «разрешено всё» — на цену и объём они не влияют. На прочее — ошибка JSON-RPC «нет метода».
//! Кто вызывает: tests/ride_680_common/mod.rs.
//! От чего зависит: axum, tokio.

use std::sync::{Arc, Mutex};

use axum::{Json, Router, routing::post};
use serde_json::{Value, json};
use tokio::sync::watch;

/// Цена газа записи, wei.
const GAS: u64 = 140_492_800;

/// Локальный узел (см. шапку).
#[derive(Clone)]
pub struct Node {
    asked: Arc<Mutex<Vec<String>>>,
    open: Arc<watch::Sender<bool>>,
}

impl Node {
    /// Сколько запросов пришло. Ошибок нет.
    pub fn asked(&self) -> usize {
        self.asked.lock().unwrap().len()
    }

    /// Открыть или закрыть ответы. Ошибок нет.
    pub fn open(&self, yes: bool) {
        self.open.send_replace(yes);
    }

    async fn answer(self, b: Value) -> Json<Value> {
        let input = b["params"][0]["input"].as_str().unwrap_or_default().to_string();
        self.asked.lock().unwrap().push(format!("{} {}", b["method"], input.get(..10).unwrap_or("")));
        let mut open = self.open.subscribe();
        let _ = open.wait_for(|x| *x).await;
        let max = "f".repeat(64);
        let result = match (b["method"].as_str().unwrap_or_default(), input.get(..10).unwrap_or("")) {
            ("eth_gasPrice", _) => format!("{GAS:#x}"),
            // allowance(address,address) — uint256.
            (_, "0xdd62ed3e") => format!("0x{max}"),
            // allowance(address,address,address) Permit2 — (uint160 amount, uint48 expiration, uint48 nonce).
            (_, "0x927da105") => format!("0x{:0>64}{:0>64}{:0>64}", "f".repeat(40), "f".repeat(12), "0"),
            _ => {
                eprintln!("узел стенда: нет ответа на {} {}", b["method"], input.get(..10).unwrap_or(""));
                let e = json!({"code": -32601, "message": "method not found"});
                return Json(json!({"jsonrpc": "2.0", "id": b["id"], "error": e}));
            }
        };
        Json(json!({"jsonrpc": "2.0", "id": b["id"], "result": result}))
    }

    /// Запускает узел (открыт). Возвращает: узел и адрес.
    pub async fn start() -> (Node, String) {
        let node = Node { asked: Arc::default(), open: Arc::new(watch::channel(true).0) };
        let n = node.clone();
        let reply = move |Json(b): Json<Value>| n.clone().answer(b);
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", socket.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
        (node, url)
    }
}
