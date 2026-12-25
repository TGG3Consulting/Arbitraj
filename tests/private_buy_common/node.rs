//! Файл: tests/private_buy_common/node.rs
//! Что делает: локальный узел и адреса каналов сцены решения 627. Каналы записывают тела запросов как есть и подпись
//! X-Flashbots-Signature; что стало с транзакцией, задаёт сцена (Fate). Номер nonce и квитанцию узел составляет сам.
//! Кто вызывает: tests/private_buy_common/mod.rs. От чего зависит: axum. Настройки: нет.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy_primitives::{B256, hex, keccak256};
use axum::extract::{Path, State};
use axum::http::{HeaderMap, StatusCode};
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};

use arb::secrets::{Vault, crypto::KdfParams};
use tokio::sync::OnceCell;
use zeroize::Zeroizing;

use super::{HEAD, NONCE};

/// Ключ кошелька сцены — один на процесс. Открытый канал сетей с профилем не шлёт транзакцию, если секреты изменились после
/// его подготовки, а номер изменения общий на процесс (secrets/vault.rs generation): свои секреты у каждой сцены срывали бы
/// отправку соседнего теста.
pub async fn vault() -> Vault {
    static VAULT: OnceCell<Vault> = OnceCell::const_new();
    let make = async || {
        let dir = std::env::temp_dir().join(format!("arb-private-buy-vault-{}", std::process::id()));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).unwrap();
        let v = Vault::locked(dir.join("secrets.enc"));
        let (pw, kdf) = (|| Zeroizing::new("local-fixture".into()), KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 });
        v.create(pw(), kdf).await.unwrap();
        v.change(pw(), "wallet.w1.key", Some(Zeroizing::new("46".repeat(32))), kdf).await.unwrap();
        v
    };
    VAULT.get_or_init(make).await.clone()
}

/// Что станет с отправленной транзакцией.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    Included,
    Reverted,
    Missed,
    /// Исходная не вошла, вошла вторая подписанная с тем же nonce — отмена.
    Cancelled,
    /// Вошла только первая из отправленных; следующая — с тем же nonce — не вошла.
    First,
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
    /// Последний окончательный блок.
    pub finalized: AtomicU64,
    /// Сколько каналы думают над ответом, мс.
    pub delay_ms: AtomicU64,
    /// extraData отдельных блоков («0x…» → текст); нет — extra.
    pub by_block: Mutex<BTreeMap<String, String>>,
    /// Методы запросов к узлу по порядку; у окончательного блока — «finalized».
    pub calls: Mutex<Vec<String>>,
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
    tokio::time::sleep(Duration::from_millis(w.delay_ms.load(Ordering::SeqCst))).await;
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

/// Квитанция транзакции `hash`. Узел Base (OP Stack) отдаёт в ней и плату за публикацию; без l1Fee трекер квитанцию не
/// принимает (send/receipt.rs read_depth). Эти поля — из записанной квитанции Base.
fn receipt(chain_id: u64, hash: &Value, fate: Fate) -> Value {
    let mut r = json!({"transactionHash": hash, "blockNumber": format!("{:#x}", HEAD + 1),
        "blockHash": B256::repeat_byte(1), "transactionIndex": "0x1", "status": if fate == Fate::Reverted { "0x0" } else { "0x1" },
        "gasUsed": "0x2b7e6", "effectiveGasPrice": "0x3b9aca00", "logs": []});
    if chain_id == 8453 {
        let recorded: Value = serde_json::from_str(include_str!("../data/base_ethereum_fee_receipts.json")).unwrap();
        for field in ["l1Fee", "daFootprintGasScalar"] {
            r[field] = recorded["base"][field].clone();
        }
    }
    r
}

fn node(w: &Wire, q: &Value) -> Value {
    let p = &q["params"];
    let (fate, sent) = (*w.fate.lock().unwrap(), hashes(w));
    // Сколько nonce занято и чья квитанция есть.
    let (taken, landed) = match fate {
        Fate::Missed | Fate::Lagging => (0, false),
        Fate::Cancelled => (usize::from(sent.len() > 1), sent.get(1).is_some_and(|h| p[0] == json!(h))),
        Fate::First => (usize::from(!sent.is_empty()), sent.first().is_some_and(|h| p[0] == json!(h))),
        Fate::Foreign => (usize::from(!sent.is_empty()), false),
        Fate::Included | Fate::Reverted => (sent.len(), !sent.is_empty()),
    };
    let fail = |code: i64, text: &str| json!({"jsonrpc": "2.0", "id": q["id"], "error": {"code": code, "message": text}});
    let now = chrono::Utc::now().timestamp();
    w.calls.lock().unwrap().push((if p[0] == "finalized" { &p[0] } else { &q["method"] }).as_str().unwrap().into());
    let extra = p[0].as_str().and_then(|b| w.by_block.lock().unwrap().get(b).cloned()).unwrap_or_else(|| w.extra.lock().unwrap().clone());
    let result = match q["method"].as_str().unwrap() {
        "eth_chainId" => json!(format!("{:#x}", w.chain_id)),
        "eth_blockNumber" => json!(format!("{HEAD:#x}")),
        // 1 gwei; газ — успешная симуляция tests/data/executor_v5_bsc_live_2026-11-23 (178 150).
        "eth_gasPrice" => json!("0x3b9aca00"),
        "eth_estimateGas" => json!("0x2b7e6"),
        "eth_getBalance" => json!("0x56bc75e2d63100000"),
        "eth_getTransactionCount" if fate == Fate::Lagging && p[1] != "latest" => return fail(-32000, "header not found"),
        // decimals().
        "eth_call" if p[0]["input"] == "0x313ce567" => json!(format!("0x{:064x}", 9)),
        // ArbGasInfo.getMinimumGasPrice — 0,02 gwei.
        "eth_call" => json!(format!("0x{:064x}", 20_000_000)),
        "eth_getTransactionCount" => {
            w.tags.lock().unwrap().push(p[1].clone());
            json!(format!("{:#x}", NONCE + taken as u64))
        }
        "eth_getBlockByNumber" if p[0] == "finalized" => json!({"number": format!("{:#x}", w.finalized.load(Ordering::SeqCst))}),
        "eth_getBlockByNumber" => json!({"number": p[0], "hash": B256::repeat_byte(1), "timestamp": format!("{now:#x}"),
            "baseFeePerGas": "0x3b9aca00", "extraData": format!("0x{}", hex::encode(extra.as_bytes())), "transactions": []}),
        "eth_getTransactionReceipt" if landed => receipt(w.chain_id, &p[0], fate),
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
        finalized: AtomicU64::new(HEAD),
        delay_ms: AtomicU64::new(0),
        by_block: Mutex::default(),
        calls: Mutex::default(),
        tags: Mutex::default(),
    });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let app = Router::new().route("/node", post(nodes)).route("/send/{id}", post(channel)).with_state(wire.clone());
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    (wire, url)
}
