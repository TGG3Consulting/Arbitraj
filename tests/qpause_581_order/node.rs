//! Файл: tests/qpause_581_order/node.rs
//! Что делает: решение 581 (Б1) — локальный узел JSON-RPC по HTTP, который отвечает только записью
//! tests/data/qpause_581_order (ответ — по блоку, контракту и данным; пакет Multicall3 aggregate3 разбирается на вызовы,
//! откат — success = false), и счётчик: сколько запросов HTTP пришло и сколько из них последовательных шагов. Шаг запроса =
//! 1 + наибольший шаг ответов, отданных до его прихода; ответ держится WAIT, поэтому одновременные запросы — один шаг.
//! Чего нет в записи — ошибка узла и строка в missing (тест её не прощает).
//! Кто вызывает: tests/qpause_581_order.rs.
//! От чего зависит: axum, flate2, sha2, alloy.
//! Настройки: нет.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy::sol_types::SolCall;
use alloy_primitives::{Bytes, hex};
use axum::extract::State;
use axum::routing::post;
use axum::{Json, Router};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

alloy::sol! {
    struct Call3 { address target; bool allowFailure; bytes callData; }
    struct Result3 { bool success; bytes returnData; }
    interface IMulti {
        function aggregate3(Call3[] calls) external payable returns (Result3[] returnData);
    }
}

/// Папка записи.
const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/qpause_581_order/");
/// Сколько держится ответ: одновременные запросы успевают прийти до первого ответа.
const WAIT: Duration = Duration::from_millis(150);

/// Запись файла `name`; sha256 — из sha256.txt.
pub fn record(name: &str) -> Value {
    let b = std::fs::read(format!("{DIR}{name}")).unwrap();
    let sums = std::fs::read_to_string(format!("{DIR}sha256.txt")).unwrap();
    let want = sums.lines().find(|l| l.ends_with(name)).unwrap().split_whitespace().next().unwrap().to_string();
    assert_eq!(hex::encode(Sha256::digest(&b)), want);
    serde_json::from_reader(flate2::read::GzDecoder::new(&b[..])).unwrap()
}

/// Счёт с последнего take: запросы, шаги, наибольший шаг отданных ответов, чего нет в записи.
#[derive(Default)]
struct Count {
    posts: usize,
    steps: usize,
    done: usize,
    missing: Vec<String>,
}

/// Узел: запись и счёт. Дешёво клонируется.
#[derive(Clone)]
pub struct Node {
    rec: Arc<Value>,
    count: Arc<Mutex<Count>>,
}

impl Node {
    /// Поднимает узел. Возвращает: его и адрес.
    pub async fn start(rec: Arc<Value>) -> (Self, String) {
        let node = Self { rec, count: Arc::default() };
        let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", socket.local_addr().unwrap());
        let app = Router::new().route("/", post(reply)).with_state(node.clone());
        tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
        (node, url)
    }

    /// (запросов, шагов) с прошлого вызова; счёт — заново. Паника — спрошено то, чего нет в записи.
    pub fn take(&self) -> (usize, usize) {
        let c = std::mem::take(&mut *self.count.lock().unwrap());
        assert!(c.missing.is_empty(), "нет в записи ({}): {:#?}", c.missing.len(), c.missing);
        (c.posts, c.steps)
    }

    /// Состояние блока по селектору {blockHash}.
    fn block(&self, tag: &Value) -> Option<&Value> {
        self.rec["blocks"].as_object()?.values().find(|b| b["header"]["hash"] == tag["blockHash"])
    }

    /// Записанный ответ контракта: Some(None) — откат, None — вызова нет в записи.
    fn view(&self, block: &Value, to: &str, data: &str) -> Option<Option<String>> {
        let v = block["calls"].get(to)?.get(data)?;
        Some(v.as_str().map(str::to_string))
    }

    /// Ответ eth_call: одиночный вызов или пакет aggregate3.
    fn call(&self, p: &Value) -> Result<Value, String> {
        let block = self.block(&p[1]).ok_or("блок")?;
        let to = p[0]["to"].as_str().unwrap_or_default().to_lowercase();
        let data = p[0].get("data").or(p[0].get("input")).and_then(Value::as_str).unwrap_or_default().to_lowercase();
        let Ok(multi) = IMulti::aggregate3Call::abi_decode(&hex::decode(&data).unwrap_or_default()) else {
            let raw = self.view(block, &to, &data).ok_or(format!("{to} {data}"))?;
            return raw.map(Value::from).ok_or("откат".into());
        };
        let mut lost = Vec::new();
        let rows: Vec<Result3> = multi
            .calls
            .iter()
            .map(|c| {
                let (to, data) = (format!("{:#x}", c.target), hex::encode_prefixed(&c.callData));
                let raw = self.view(block, &to, &data).unwrap_or_else(|| {
                    lost.push(format!("{to} {data}"));
                    None
                });
                let bytes = raw.map(|r| Bytes::from(hex::decode(r).unwrap()));
                Result3 { success: bytes.is_some(), returnData: bytes.unwrap_or_default() }
            })
            .collect();
        self.count.lock().unwrap().missing.extend(lost);
        Ok(json!(hex::encode_prefixed(IMulti::aggregate3Call::abi_encode_returns(&rows))))
    }

    /// Ответ на один запрос. Ошибка — чего нет в записи.
    fn answer(&self, q: &Value) -> Result<Value, String> {
        let p = &q["params"];
        let low = |v: &Value| v.as_str().unwrap_or_default().to_lowercase();
        let known = |v: Option<&Value>| v.cloned().ok_or(q.to_string());
        match q["method"].as_str().unwrap_or_default() {
            "eth_chainId" => Ok(json!("0x1")),
            "eth_getBlockByNumber" => {
                let blocks = self.rec["blocks"].as_object().unwrap();
                known(blocks.values().map(|b| &b["header"]).find(|h| h["number"] == p[0]))
            }
            "eth_getCode" => known(self.rec["code"].get(low(&p[0]))),
            "eth_getStorageAt" => {
                let b = self.block(&p[2]).ok_or("блок")?;
                known(b["storage"].get(low(&p[0])).and_then(|s| s.get(low(&p[1]))))
            }
            "eth_call" => self.call(p),
            _ => Err(q.to_string()),
        }
    }
}

/// Обработчик POST: одиночный запрос или пачка JSON-RPC — один запрос HTTP.
async fn reply(State(n): State<Node>, Json(body): Json<Value>) -> Json<Value> {
    let step = {
        let mut c = n.count.lock().unwrap();
        c.posts += 1;
        let step = c.done + 1;
        c.steps = c.steps.max(step);
        step
    };
    let one = |q: &Value| match n.answer(q) {
        Ok(v) => json!({"jsonrpc": "2.0", "id": q["id"], "result": v}),
        Err(why) => {
            n.count.lock().unwrap().missing.push(why);
            json!({"jsonrpc": "2.0", "id": q["id"], "error": {"code": -32000, "message": "нет в записи"}})
        }
    };
    let out = match body.as_array() {
        Some(list) => Value::Array(list.iter().map(one).collect()),
        None => one(&body),
    };
    tokio::time::sleep(WAIT).await;
    let mut c = n.count.lock().unwrap();
    c.done = c.done.max(step);
    Json(out)
}
