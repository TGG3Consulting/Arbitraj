//! Файл: venues/bsc_dex/replay_node.rs
//! Что делает: для тестов — локальный узел по записи: на точно такой же запрос (метод и параметры) отдаёт записанный
//! ответ, на прочие — ошибку «нет в записи». Считает запросы, HTTP-обращения и последовательные шаги: шаг — обращения,
//! которые шли одновременно (каждый ответ задержан на DELAY).
//! Кто вызывает: pools/plugin_swap_fee_tests.rs, pools/load_woo_tests.rs, quote/registered_v3_router_tests.rs.
//! От чего зависит: axum, hashflow/recovery_tests.rs (окружение). Настройки: нет.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_primitives::Address;
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};

use super::hashflow::recovery_tests::{directory, parts};
use super::parts::Parts;
use crate::settings::scope::Scope;

const DELAY: Duration = Duration::from_millis(40);

/// Что пришло узлу.
#[derive(Default)]
pub struct Seen {
    /// Методы JSON-RPC по порядку (элемент пачки — отдельно), кроме eth_chainId.
    methods: Vec<String>,
    http: usize,
    steps: usize,
    open: usize,
}

pub struct Node {
    pub parts: Parts,
    seen: Arc<Mutex<Seen>>,
}

impl Node {
    /// Счёт с нуля. Возвращает прежний (запросов, обращений, шагов). Ошибок нет.
    pub fn take(&self) -> (usize, usize, usize) {
        let s = std::mem::take(&mut *self.seen.lock().unwrap());
        (s.methods.len(), s.http, s.steps)
    }

    /// Настройка площадки или DEX.
    pub async fn set(&self, name: &str, scope: Scope, v: Value) {
        self.parts
            .ctx
            .settings
            .set(name, scope, Some(v), "тест")
            .await
            .unwrap();
    }
}

/// Узел сети `chain` (площадка `venue`, dex.chain `net`) по строкам записи [{method, params, result}]; методы `missing`
/// узел не знает.
pub async fn start(
    tag: &str,
    (chain, venue, net): (u64, &str, &str),
    rows: Vec<Value>,
    missing: &'static [&'static str],
) -> Node {
    let parts = parts(&directory(tag, chain), chain, Address::ZERO).await;
    let socket = tokio::net::TcpListener::bind(("127.0.0.1", 0))
        .await
        .unwrap();
    let endpoint = format!("http://{}/", socket.local_addr().unwrap());
    let (rows, seen) = (Arc::new(rows), Arc::new(Mutex::new(Seen::default())));
    let shared = seen.clone();
    let handler = move |Json(body): Json<Value>| {
        let (rows, seen) = (rows.clone(), shared.clone());
        async move {
            let list = match &body {
                Value::Array(list) => list.clone(),
                one => vec![one.clone()],
            };
            let counted: Vec<String> = list
                .iter()
                .filter_map(|q| q["method"].as_str())
                .filter(|m| *m != "eth_chainId")
                .map(str::to_string)
                .collect();
            let real = !counted.is_empty();
            if real {
                let mut s = seen.lock().unwrap();
                s.steps += usize::from(s.open == 0);
                (s.open, s.http) = (s.open + 1, s.http + 1);
                s.methods.extend(counted);
            }
            let one = |q: &Value| {
                let method = q["method"].as_str().unwrap();
                let error = |code: i64, text: String| json!({"jsonrpc":"2.0","id":q["id"],"error":{"code":code,"message":text}});
                if method == "eth_chainId" {
                    return json!({"jsonrpc":"2.0","id":q["id"],"result":format!("{chain:#x}")});
                }
                if missing.contains(&method) {
                    return error(
                        -32601,
                        format!("the method {method} does not exist/is not available"),
                    );
                }
                match rows
                    .iter()
                    .find(|r| r["method"] == q["method"] && r["params"] == q["params"])
                {
                    Some(r) => json!({"jsonrpc":"2.0","id":q["id"],"result":r["result"]}),
                    None => error(-32000, format!("нет в записи: {method} {}", q["params"])),
                }
            };
            let out: Vec<Value> = list.iter().map(one).collect();
            tokio::time::sleep(DELAY).await;
            if real {
                let mut s = seen.lock().unwrap();
                s.open = s.open.saturating_sub(1);
            }
            Json(if body.is_array() {
                Value::Array(out)
            } else {
                out.into_iter().next().unwrap()
            })
        }
    };
    let srv = Router::new().route("/", post(handler));
    tokio::spawn(async move { axum::serve(socket, srv).await.unwrap() });
    let node = Node { parts, seen };
    let scope = Scope::Venue(venue.into());
    for (k, v) in [
        ("dex.chain", json!(net)),
        ("dex.evm_chain_id", json!(chain)),
        ("bsc.node_http_url", json!(endpoint)),
        ("bsc.node_http_rps", json!(1000)),
    ] {
        node.set(k, scope.clone(), v).await;
    }
    for (k, v) in [
        ("http.timeout_ms", 3000),
        ("http.body_idle_ms", 5000),
        ("http.total_ms", 8000),
        ("http.max_body_bytes", 2_000_000),
    ] {
        node.set(k, Scope::Global, json!(v)).await;
    }
    node
}

/// Настройки DEX `id` из справочника config/first_run_dex.json.
pub async fn profile(node: &Node, id: &str) {
    let all: Vec<Value> =
        serde_json::from_str(include_str!("../../../config/first_run_dex.json")).unwrap();
    let row = all.iter().find(|r| r["id"] == id).unwrap();
    for (k, v) in row["settings"].as_object().unwrap() {
        node.set(k, Scope::Dex(id.into()), v.clone()).await;
    }
}
