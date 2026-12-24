//! Файл: tests/private_buy_common/node.rs
//! Что делает: локальный узел и адреса каналов сцены решения 627. Каналы записывают тела запросов как есть и подпись
//! X-Flashbots-Signature; что стало с транзакцией, задаёт сцена (Fate). Номер nonce и квитанцию узел составляет сам.
//! Кто вызывает: tests/private_buy_common/mod.rs. От чего зависит: axum. Настройки: нет.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use alloy_primitives::{B256, hex, keccak256};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};

use super::{HEAD, NONCE};

/// Что станет с отправленной транзакцией.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    Included,
    Reverted,
    Missed,
    /// Исходная не вошла, вошла вторая подписанная с тем же nonce — отмена.
    Cancelled,
    /// Nonce занят, квитанции наших транзакций нет.
    Foreign,
    /// Не вошла, а узел не знает nonce на новых блоках.
    Lagging,
}

/// Узел и каналы сцены.
pub struct Wire {
    chain_id: u64,
    /// Отправки: (канал, тело) по порядку.
    pub posts: Mutex<Vec<(String, Value)>>,
    /// Подписи запросов по каналам.
    pub signatures: Mutex<BTreeMap<String, String>>,
    /// Ответ канала вместо «принят»: (код HTTP, текст).
    pub replies: Mutex<BTreeMap<String, (u16, String)>>,
    pub fate: Mutex<Fate>,
    /// extraData блоков.
    pub extra: Mutex<String>,
    /// Метки блока, на которых спрашивали nonce.
    pub tags: Mutex<Vec<Value>>,
}

/// Подписанные байты из тела отправки: одиночная — строкой, бандл — первая транзакция.
pub fn raw_of(body: &Value) -> String {
    let p = &body["params"][0];
    p.as_str().or_else(|| p["txs"][0].as_str()).unwrap().to_string()
}

async fn channel(State(w): State<Arc<Wire>>, Path(id): Path<String>, head: HeaderMap, Json(q): Json<Value>) -> (StatusCode, String) {
    if q["method"] == "eth_chainId" {
        return (StatusCode::OK, json!({"jsonrpc": "2.0", "id": q["id"], "result": format!("{:#x}", w.chain_id)}).to_string());
    }
    if let Some(s) = head.get("X-Flashbots-Signature") {
        w.signatures.lock().unwrap().insert(id.clone(), s.to_str().unwrap().into());
    }
    let hash = keccak256(hex::decode(raw_of(&q)).unwrap());
    w.posts.lock().unwrap().push((id.clone(), q.clone()));
    if let Some((status, text)) = w.replies.lock().unwrap().get(&id) {
        return (StatusCode::from_u16(*status).unwrap(), text.clone());
    }
    (StatusCode::OK, json!({"jsonrpc": "2.0", "id": q["id"], "result": hash}).to_string())
}

/// Хеши разных транзакций, которые пришли в каналы, по порядку.
fn hashes(w: &Wire) -> Vec<B256> {
    let mut out = Vec::new();
    for (_, body) in w.posts.lock().unwrap().iter() {
        let h = keccak256(hex::decode(raw_of(body)).unwrap());
        if !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

fn node(w: &Wire, q: &Value) -> Value {
    let p = &q["params"];
    let (fate, sent) = (*w.fate.lock().unwrap(), hashes(w));
    let taken = match fate {
        Fate::Missed | Fate::Lagging => false,
        Fate::Cancelled => sent.len() > 1,
        Fate::Included | Fate::Reverted | Fate::Foreign => !sent.is_empty(),
    };
    let landed = taken && fate != Fate::Foreign && (fate != Fate::Cancelled || p[0] == json!(sent[1]));
    let fail = |code: i64, text: &str| json!({"jsonrpc": "2.0", "id": q["id"], "error": {"code": code, "message": text}});
    let now = chrono::Utc::now().timestamp();
    let result = match q["method"].as_str().unwrap() {
        "eth_chainId" => json!(format!("{:#x}", w.chain_id)),
        "eth_blockNumber" => json!(format!("{HEAD:#x}")),
        // 1 gwei; газ — успешная симуляция tests/data/executor_v5_bsc_live_2026-11-23 (178 150).
        "eth_gasPrice" => json!("0x3b9aca00"),
        "eth_estimateGas" => json!("0x2b7e6"),
        "eth_getBalance" => json!("0x56bc75e2d63100000"),
        "eth_getTransactionCount" if fate == Fate::Lagging && p[1] != "latest" => return fail(-32000, "header not found"),
        // ArbGasInfo.getMinimumGasPrice — 0,02 gwei.
        "eth_call" => json!(format!("0x{:064x}", 20_000_000)),
        "eth_getTransactionCount" => {
            w.tags.lock().unwrap().push(p[1].clone());
            json!(format!("{:#x}", NONCE + u64::from(taken)))
        }
        "eth_getBlockByNumber" => json!({"number": p[0], "hash": B256::repeat_byte(1), "timestamp": format!("{now:#x}"),
            "baseFeePerGas": "0x3b9aca00", "extraData": format!("0x{}", hex::encode(w.extra.lock().unwrap().as_bytes())), "transactions": []}),
        "eth_getTransactionReceipt" if landed => json!({"transactionHash": p[0], "blockNumber": format!("{:#x}", HEAD + 1),
            "blockHash": B256::repeat_byte(1), "transactionIndex": "0x1", "status": if fate == Fate::Reverted { "0x0" } else { "0x1" },
            "gasUsed": "0x2b7e6", "effectiveGasPrice": "0x3b9aca00", "logs": []}),
        "eth_getTransactionReceipt" | "eth_getTransactionByHash" => Value::Null,
        m => return fail(-32601, &format!("узел теста: {m}")),
    };
    json!({"jsonrpc": "2.0", "id": q["id"], "result": result})
}

/// Одиночный запрос или пачка.
async fn nodes(State(w): State<Arc<Wire>>, Json(body): Json<Value>) -> Json<Value> {
    Json(match body {
        Value::Array(all) => all.iter().map(|q| node(&w, q)).collect(),
        q => node(&w, &q),
    })
}

/// Запускает узел (/node) и каналы (/send/<канал>). Возвращает: записи и адрес сервера.
pub async fn start(chain_id: u64) -> (Arc<Wire>, String) {
    let wire = Arc::new(Wire {
        chain_id,
        posts: Mutex::default(),
        signatures: Mutex::default(),
        replies: Mutex::default(),
        fate: Mutex::new(Fate::Included),
        extra: Mutex::default(),
        tags: Mutex::default(),
    });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let app = Router::new().route("/node", post(nodes)).route("/send/{id}", post(channel)).with_state(wire.clone());
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    (wire, url)
}
