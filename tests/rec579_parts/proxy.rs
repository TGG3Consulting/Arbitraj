//! Файл: tests/rec579_parts/proxy.rs (модуль бинарника записи tests/rec579.rs)
//! Что делает: решение 579, этап 2 (проект рев.6, заметки судьи — nocex/design.md §11; Р4-Б2, Р5-Н1) — свой прокси узла
//! на 127.0.0.1:<свободный порт> внутри процесса записи. bsc.node_http_url временных настроек указывает на него — другого
//! пути к узлу у сборки записи нет:
//! - запрос (одиночный или пачка) — каждый элемент только из перечня METHODS; хоть один вне перечня — ответ-ошибка на всю
//!   пачку БЕЗ обращения к узлу, имя метода — в счётчик отказов (вывод);
//! - предел — RPS запросов в секунду (каждый элемент пачки — запрос): общий шлюз ждёт до обращения к узлу;
//! - узлу уходит разобранный JSON (Н4); пара «запрос → ответ» узла — строкой JSON в raw.jsonl; счётчик методов и
//!   наибольшее ожидание шлюза (Н9) — в вывод.
//!
//! Кто вызывает: tests/rec579.rs.
//! От чего зависит: axum (HTTP-сервер), reqwest (узел ARB_REC_NODE), tokio.
//! Настройки: нет (узел — переменная окружения ARB_REC_NODE).

use std::collections::BTreeMap;
use std::io::Write;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::extract::State;
use axum::routing::post;
use serde_json::{Value, json};

/// Перечень методов чтения (§11, по коду пути Т1а / Т6). Нет: send*, eth_sendBundle, eth_subscribe, debug_*, trace_*,
/// eth_getProof. eth_getBlockReceipts — с 24.12 (суд, решение 616): без ленты квитанций пробы налогов ждут, узел записи —
/// публичный.
pub const METHODS: &[&str] = &[
    "eth_chainId",
    "eth_blockNumber",
    "eth_getBlockByNumber",
    "eth_getBlockByHash",
    "eth_getBlockReceipts",
    "eth_call",
    "eth_simulateV1",
    "eth_estimateGas",
    "eth_createAccessList",
    "eth_getLogs",
    "eth_getBalance",
    "eth_getCode",
    "eth_getStorageAt",
    "eth_getTransactionCount",
    "eth_getTransactionReceipt",
    "eth_getTransactionByHash",
    "eth_gasPrice",
    "eth_feeHistory",
];

/// Предел запросов к узлу в секунду (§11: узел живого бота).
pub const RPS: u32 = 5;

/// Состояние прокси: узел, шлюз темпа, счётчики, сырой файл.
pub struct Rec {
    node: String,
    http: reqwest::Client,
    gate: tokio::sync::Mutex<Instant>,
    pub counts: Mutex<BTreeMap<String, u64>>,
    pub refused: Mutex<BTreeMap<String, u64>>,
    /// Н9 критики этапа 2: наибольшее ожидание шлюза темпа одним запросом (мс) — в вывод.
    pub max_wait_ms: Mutex<u128>,
    raw: Mutex<std::fs::File>,
}

impl Rec {
    /// Что делает: сколько раз узлу ушёл метод `m`. Ошибок нет.
    pub fn count(&self, m: &str) -> u64 {
        self.counts.lock().unwrap().get(m).copied().unwrap_or(0)
    }
}

/// Что делает: поднимает прокси. Принимает: адрес узла, путь сырого файла. Возвращает: состояние и адрес прокси.
/// Паника — порт не занять или файл не создать (это запись, не бот).
pub async fn serve(node: String, raw: &std::path::Path) -> (Arc<Rec>, String) {
    let rec = Arc::new(Rec {
        node,
        http: reqwest::Client::new(),
        gate: tokio::sync::Mutex::new(Instant::now()),
        counts: Default::default(),
        refused: Default::default(),
        max_wait_ms: Default::default(),
        raw: Mutex::new(std::fs::File::create(raw).unwrap()),
    });
    let app = axum::Router::new()
        .route("/", post(handle))
        .with_state(rec.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
    (rec, url)
}

/// Что делает: один HTTP-запрос клиента (см. шапку). Ошибок нет: ошибка — ответом JSON-RPC.
async fn handle(State(rec): State<Arc<Rec>>, body: String) -> String {
    let Ok(v) = serde_json::from_str::<Value>(&body) else {
        return json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32700, "message": "rec579: не JSON"}}).to_string();
    };
    let items: Vec<&Value> = match &v {
        Value::Array(a) => a.iter().collect(),
        one => vec![one],
    };
    let methods: Vec<String> = items
        .iter()
        .map(|i| i["method"].as_str().unwrap_or("").to_string())
        .collect();
    let bad: Vec<&String> = methods
        .iter()
        .filter(|m| !METHODS.contains(&m.as_str()))
        .collect();
    if !bad.is_empty() {
        for m in &bad {
            *rec.refused.lock().unwrap().entry((*m).clone()).or_default() += 1;
        }
        let errs: Vec<Value> = items
            .iter()
            .map(|i| json!({"jsonrpc": "2.0", "id": i["id"], "error": {"code": -32601, "message": "rec579: метод вне перечня §11"}}))
            .collect();
        return match v {
            Value::Array(_) => Value::Array(errs).to_string(),
            _ => errs[0].to_string(),
        };
    }
    {
        let t0 = Instant::now();
        let mut next = rec.gate.lock().await;
        for _ in &items {
            let now = Instant::now();
            if *next > now {
                tokio::time::sleep(*next - now).await;
            }
            *next = (*next).max(Instant::now()) + Duration::from_secs(1) / RPS;
        }
        let waited = t0.elapsed().as_millis();
        let mut m = rec.max_wait_ms.lock().unwrap();
        *m = (*m).max(waited);
    }
    // Н4 критики этапа 2: узлу уходит разобранный JSON (то, что проверено перечнем), а не исходный текст тела.
    let parsed = v.to_string();
    let resp = rec
        .http
        .post(&rec.node)
        .header("content-type", "application/json")
        .body(parsed.clone())
        .send()
        .await;
    let text = match resp {
        Ok(r) => r.text().await.unwrap_or_default(),
        Err(e) => json!({"jsonrpc": "2.0", "id": null, "error": {"code": -32000, "message": format!("rec579: узел: {e}")}})
            .to_string(),
    };
    for m in methods {
        *rec.counts.lock().unwrap().entry(m).or_default() += 1;
    }
    let line = json!({"req": parsed, "resp": text}).to_string();
    let mut f = rec.raw.lock().unwrap();
    let _ = writeln!(f, "{line}");
    text
}
