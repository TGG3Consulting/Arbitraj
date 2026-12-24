//! Файл: tests/ladder_path/node.rs
//! Что делает: локальный узел JSON-RPC для сквозных тестов видов с лесенкой (решение 605). Два режима:
//! • проигрывание (обычный cargo test) — на тот же (метод, параметры) записанный ответ; чего в записи нет — ошибка
//!   «нет в записи» и строка в missing (тест требует пустой список);
//! • запись (ARB_LADDER_RECORD = адрес публичного узла; ladder-record.yml) — запрос уходит узлу, только
//!   чтение (READ), теги latest / pending заменены закреплённым блоком; ответ пишется в tests/data/ladder_path/<имя>.
//! Развёрнутые для теста контракты (overlay: ещё не развёрнутые модуль и исполнитель) — код и слоты подмены: eth_getCode и
//! eth_getStorageAt отвечает сам узел теста, в eth_call и eth_simulateV1 подмена добавляется к запросу записи.
//! Заявки мейкера книг ончейн (пролог) — tests/ladder_path/prologue.rs.
//! Кто вызывает: tests/ladder_path/scene.rs. От чего зависит: upstream.rs, prologue.rs, axum, reqwest, flate2. Моков ответов сети нет.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{Json, Router, extract::DefaultBodyLimit, routing::post};
use serde_json::{Value, json};

use super::prologue::Prologue;
use super::upstream::ask;

const READ: &[&str] = &["eth_call", "eth_simulateV1", "eth_getBlockByNumber", "eth_getBlockByHash", "eth_getCode", "eth_getStorageAt",
    "eth_chainId", "eth_gasPrice", "eth_getLogs", "eth_getBalance", "eth_getTransactionCount", "eth_estimateGas"];

/// Контракт теста: код и слоты (адрес — ключ, hex в нижнем регистре).
pub type Overlay = BTreeMap<String, (String, BTreeMap<String, String>)>;

struct State {
    file: PathBuf,
    upstream: Option<String>,
    http: reqwest::Client,
    block: u64,
    overlay: Overlay,
    prologue: Prologue,
    calls: Mutex<BTreeMap<String, Value>>,
    missing: Mutex<Vec<String>>,
    asked: AtomicUsize,
}

/// Узел теста (см. шапку).
#[derive(Clone)]
pub struct Node {
    pub url: String,
    pub block: u64,
    state: Arc<State>,
}

/// Узел записи `name`: закреплённый блок (None — голова − 5 при записи), контракты теста. Паника — записи нет.
pub async fn start(name: &str, pin: Option<u64>, overlay: Overlay) -> Node {
    start_after(name, pin, overlay, Prologue::default()).await
}

/// То же, что start, с прологом: заявки условного мейкера стоят до каждого запроса бота. Паника — записи нет.
pub async fn start_after(name: &str, pin: Option<u64>, overlay: Overlay, prologue: Prologue) -> Node {
    let file = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("tests/data/ladder_path/{name}.json.gz"));
    let upstream = std::env::var("ARB_LADDER_RECORD").ok();
    let http = reqwest::Client::builder().timeout(Duration::from_secs(60)).build().unwrap();
    let (block, calls) = match &upstream {
        None => {
            let raw = std::fs::File::open(&file).unwrap_or_else(|e| panic!("нет записи {}: {e}", file.display()));
            let doc: Value = serde_json::from_reader(flate2::read::GzDecoder::new(raw)).unwrap();
            let calls = doc["calls"].as_object().unwrap().iter().map(|(k, v)| (k.clone(), v.clone())).collect();
            (doc["block"].as_u64().unwrap(), calls)
        }
        Some(url) => {
            let head = ask(&http, url, "eth_blockNumber", &json!([])).await["result"].as_str().unwrap().to_string();
            (pin.unwrap_or(u64::from_str_radix(&head[2..], 16).unwrap() - 5), BTreeMap::new())
        }
    };
    let state = Arc::new(State { file, upstream, http, block, overlay, prologue, calls: Mutex::new(calls), missing: Mutex::default(), asked: AtomicUsize::default() });
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    let s = state.clone();
    let respond = move |Json(body): Json<Value>| {
        let s = s.clone();
        async move {
            let Value::Array(list) = body else { return Json(answer(&s, &body).await) };
            let mut out = Vec::with_capacity(list.len());
            for q in &list {
                out.push(answer(&s, q).await);
            }
            Json(Value::Array(out))
        }
    };
    let app = Router::new().route("/", post(respond)).layer(DefaultBodyLimit::disable());
    tokio::spawn(async move { axum::serve(socket, app).await.unwrap() });
    Node { url, block, state }
}

/// Параметры для публичного узла: закреплённый блок вместо тега, контракты теста — подменой состояния.
fn pinned(s: &State, method: &str, params: &Value) -> Value {
    let mut p = params.clone();
    for v in p.as_array_mut().into_iter().flatten().filter(|v| **v == "latest" || **v == "pending") {
        *v = json!(format!("{:#x}", s.block));
    }
    if s.overlay.is_empty() || !["eth_call", "eth_simulateV1", "eth_estimateGas"].contains(&method) {
        return p;
    }
    let slot = if method == "eth_simulateV1" {
        &mut p[0]["blockStateCalls"][0]["stateOverrides"]
    } else {
        let list = p.as_array_mut().unwrap();
        list.resize(list.len().max(3), json!({}));
        &mut p[2]
    };
    for (a, (code, state)) in &s.overlay {
        // Своя подмена запроса (баланс, слот) остаётся, к ней добавляется контракт теста.
        let own = &mut slot[a.as_str()];
        own["code"] = json!(code);
        for (k, v) in state {
            own["stateDiff"][k.as_str()] = json!(v);
        }
    }
    p
}

/// Ответ на один вызов (см. шапку). Паника — метод не из READ.
async fn answer(s: &State, q: &Value) -> Value {
    let (method, params) = (q["method"].as_str().unwrap_or_default(), &q["params"]);
    let done = |v: Value| json!({"jsonrpc": "2.0", "id": q["id"], "result": v});
    if method == "eth_blockNumber" {
        return done(json!(format!("{:#x}", s.block)));
    }
    s.asked.fetch_add(1, Ordering::Relaxed);
    let to = params[0].as_str().unwrap_or_default().to_lowercase();
    if let Some((code, state)) = s.overlay.get(&to) {
        match method {
            "eth_getCode" => return done(json!(code)),
            "eth_getStorageAt" => {
                let zero = format!("0x{:064x}", 0);
                return done(json!(state.get(&params[1].as_str().unwrap_or_default().to_lowercase()).unwrap_or(&zero)));
            }
            _ => {}
        }
    }
    let key = format!("{method} {params}");
    let known = s.calls.lock().unwrap().get(&key).cloned();
    let reply = match (known, &s.upstream) {
        (Some(v), _) => v, // уже записан
        (None, Some(url)) => {
            assert!(READ.contains(&method), "метод {method} не для чтения");
            let sent = pinned(s, method, params);
            let mut got = match s.prologue.put(method, &sent, s.block) {
                None => ask(&s.http, url, method, &sent).await,
                Some((m, p)) => s.prologue.strip(method, &sent, s.block, ask(&s.http, url, m, &p).await),
            };
            for k in ["id", "jsonrpc"] {
                got.as_object_mut().unwrap().remove(k);
            }
            s.calls.lock().unwrap().insert(key, got.clone());
            got
        }
        (None, None) => {
            s.missing.lock().unwrap().push(key.chars().take(400).collect());
            json!({"error": {"code": -32000, "message": "нет в записи"}})
        }
    };
    let mut out = json!({"jsonrpc": "2.0", "id": q["id"]});
    for (k, v) in reply.as_object().into_iter().flatten() {
        out[k] = v.clone();
    }
    out
}

impl Node {
    /// Адрес исполнителя теста (overlay.rs EXECUTOR), если он развёрнут в overlay. Ошибок нет.
    pub fn executor(&self) -> Option<String> {
        self.state.overlay.contains_key(super::overlay::EXECUTOR).then(|| super::overlay::EXECUTOR.to_string())
    }

    /// Идёт ли запись. Ошибок нет.
    pub fn recording(&self) -> bool { self.state.upstream.is_some() }

    /// Сколько разных запросов узел видел (записанных и недостающих). Ошибок нет.
    pub fn seen(&self) -> usize { self.state.calls.lock().unwrap().len() + self.state.missing.lock().unwrap().len() }

    /// Сколько вопросов узлу задано, с повторами (без eth_blockNumber). Ошибок нет.
    pub fn asked(&self) -> usize { self.state.asked.load(Ordering::Relaxed) }

    /// Конец теста: запись — файл; проигрывание — каждый запрос был в записи. Паника — чего-то в записи нет.
    pub fn finish(&self, note: &str) {
        let s = &self.state;
        let Some(url) = &s.upstream else {
            let m = s.missing.lock().unwrap();
            assert!(m.is_empty(), "нет в записи {} вызовов, первые: {:#?}", m.len(), &m[..m.len().min(5)]);
            return;
        };
        std::fs::create_dir_all(s.file.parent().unwrap()).unwrap();
        let doc = json!({"source": url, "note": note, "block": s.block, "maker": s.prologue.calls, "overlay": s.overlay.keys().collect::<Vec<_>>(), "calls": *s.calls.lock().unwrap()});
        let mut z = flate2::write::GzEncoder::new(std::fs::File::create(&s.file).unwrap(), flate2::Compression::best());
        z.write_all(doc.to_string().as_bytes()).unwrap();
        z.finish().unwrap();
        println!("записано: {} ({} вызовов)", s.file.display(), s.calls.lock().unwrap().len());
    }
}
