//! Файл: tests/kept_630_common/mod.rs
//! Что делает: общее для тестов решения 630 (tests/bsc_dex_quote_kept_630.rs, bsc_dex_quote_kept_trade_630.rs): локальный
//! узел, который отвечает с задержкой или по звонку теста и помнит запросы, и окружение для НАСТОЯЩЕЙ котировки
//! (Quoting::quote) монеты, чьи decimals ещё не прочитаны и цены газа ещё нет.
//! Данные: decimals() — записанный ответ USDT BSC (tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json), один на все
//! токены (у route_common адреса монет условные, decimals у всех 18); цена газа — из
//! tests/data/bsc_queue_incident_2026-12-04/txs.jsonl (140 492 800 wei); на прочие методы — ошибка JSON-RPC «нет метода».
//! Пулы — запись маршрута CAKE (route_common). Кто вызывает: названные тесты. От чего зависит: tests/route_common.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};
use std::time::Duration;

use chrono::Utc;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

use arb::core::types::Asset;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::node::head_age::BlockTime;
use arb::venues::bsc_dex::quote::Quoting;
use arb::venues::bsc_dex::tokens::Tokens;

use super::route_common::{self, CAKE, USDT};

const RAW_RPC: &str = "tests/data/executor_v5_bsc_live_2026-11-23/raw_rpc.json";
/// Селектор decimals().
const DECIMALS: &str = "0x313ce567";
/// Цена газа записи, wei.
pub const GAS: u64 = 140_492_800;

/// Запрос к узлу: что спросили и звонок «ответь».
struct Asked {
    what: String,
    answer: Arc<Semaphore>,
}

/// Локальный узел.
#[derive(Clone, Default)]
pub struct Node(Arc<Mutex<Vec<Asked>>>);

impl Node {
    /// Все запросы по порядку: «decimals адрес» или имя метода. Ошибок нет.
    pub fn asked(&self) -> Vec<String> {
        self.0.lock().unwrap().iter().map(|a| a.what.clone()).collect()
    }

    /// Ответить на запрос номер `i`. Ошибок нет (паника — такого запроса нет).
    pub fn answer(&self, i: usize) {
        self.0.lock().unwrap()[i].answer.add_permits(1);
    }

    /// Ждёт запрос номер `n` (с нуля) не дольше 10 с. Возвращает: что спросили. Паника — запроса нет.
    pub async fn nth(&self, n: usize) -> String {
        for _ in 0..1_000 {
            if let Some(x) = self.asked().get(n) {
                return x.clone();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("запроса № {n} к узлу нет: {:?}", self.asked());
    }
}

/// Записанный ответ decimals(). Паника — записи нет.
fn recorded_decimals() -> Value {
    let all: Vec<Value> = serde_json::from_str(&std::fs::read_to_string(RAW_RPC).unwrap()).unwrap();
    let hit = all.iter().find(|e| e["params"][0]["input"] == json!(DECIMALS));
    hit.expect("запись decimals()")["result"].clone()
}

/// Что спросили и что ответить.
fn reply(v: &Value) -> (String, Value) {
    let method = v["method"].as_str().unwrap_or("?").to_string();
    if method == "eth_gasPrice" {
        return (method, json!({"jsonrpc": "2.0", "id": v["id"], "result": format!("{GAS:#x}")}));
    }
    if v["params"][0]["input"] == json!(DECIMALS) {
        let what = format!("decimals {}", v["params"][0]["to"].as_str().unwrap_or("?").to_lowercase());
        return (what, json!({"jsonrpc": "2.0", "id": v["id"], "result": recorded_decimals()}));
    }
    let e = json!({"code": -32601, "message": "method not found"});
    (method, json!({"jsonrpc": "2.0", "id": v["id"], "error": e}))
}

/// Запускает узел. Принимает: задержку ответа (None — отвечает по звонку answer). Возвращает: узел и его адрес.
async fn start(delay: Option<Duration>) -> (Node, String) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let node = Node::default();
    let n = node.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let n = n.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 64 * 1024];
                let k = s.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..k]).to_string();
                let v: Value = serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap_or("")).unwrap_or(Value::Null);
                let (what, body) = reply(&v);
                let answer = Arc::new(Semaphore::new(0));
                n.0.lock().unwrap().push(Asked { what, answer: answer.clone() });
                match delay {
                    Some(d) => tokio::time::sleep(d).await,
                    None => answer.acquire().await.unwrap().forget(),
                }
                let body = body.to_string();
                let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close";
                let r = format!("{head}\r\ncontent-length: {}\r\n\r\n{body}", body.len());
                let _ = s.write_all(r.as_bytes()).await;
            });
        }
    });
    (node, url)
}

/// CAKE записи. Ошибок нет.
pub fn cake() -> Asset {
    Asset { chain: None, ticker: "CAKE".into(), contract: Some(CAKE) }
}

/// Окружение настоящей котировки: пулы записи, одно место счёта, свежая голова, готовый канал; decimals и цены газа в
/// памяти нет. Принимает: задержку ответа узла. Возвращает: котировку и узел.
pub async fn scene(delay: Option<Duration>) -> (Quoting, Node) {
    let p = route_common::parts().await;
    route_common::channel(&p, "club48", "bundle").await;
    let (node, url) = start(delay).await;
    let v = || Scope::Venue("bsc_dex".into());
    for (k, s, val) in [
        ("bsc.node_http_url", Scope::Global, json!(url)),
        ("bsc.node_http_rps", Scope::Global, json!(1_000)),
        ("http.timeout_ms", Scope::Global, json!(600_000)),
        ("http.body_idle_ms", Scope::Global, json!(600_000)),
        ("http.total_ms", Scope::Global, json!(600_000)),
        ("http.max_body_bytes", Scope::Global, json!(1_000_000)),
        ("cpu.threads_max", Scope::Global, json!(1)),
        ("dex.router_mode", v(), json!("graph")),
        ("dex.swap_mode", v(), json!("direct")),
        ("dex.gas_mode", v(), json!("legacy")),
        ("send.gas_price_markup_pct", v(), json!("0")),
        ("feed.stale_after_ms", v(), json!(600_000)),
        ("feed.max_block_age_ms", v(), json!(600_000)),
    ] {
        p.ctx.settings.set(k, s, Some(val), "тест").await.unwrap();
    }
    let mut q = p.quoting();
    // Новая монета: токены известны, decimals ещё никто не читал.
    q.tokens = Tokens::default();
    q.tokens.set(&[Asset { chain: None, ticker: "USDT".into(), contract: Some(USDT) }, cake()]);
    let now = u64::try_from(Utc::now().timestamp_millis()).unwrap();
    q.heads.observe(100);
    q.heads.remember_time(100, BlockTime { secs: now / 1000, millis: now });
    (q, node)
}
