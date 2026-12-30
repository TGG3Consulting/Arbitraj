//! Файл: venues/deep_tests/env.rs
//! Что делает: окружение проверки контракта quote_deep (mod.rs) — настройки, журнал и локальный сервер, который запоминает адрес и время
//! запроса и отвечает телом, заданным тестом (записи tests/data).
//! Кто вызывает: venues/deep_tests/mod.rs. От чего зависит: axum, settings, storage.
use std::sync::{Arc, Mutex};

use axum::extract::{OriginalUri, State};
use chrono::{DateTime, Utc};
use serde_json::{Value, json};

use crate::settings::{scope::Scope, store::Store};
use crate::storage::{db::Db, journal::Journal, raw_log::RawLog};

/// Тело ответа и последний запрос: адрес, когда пришёл.
type Last = (String, String, Option<DateTime<Utc>>);

/// Сервер.
#[derive(Clone, Default)]
pub struct Srv(pub Arc<Mutex<Last>>);

pub struct Env {
    pub settings: Store,
    pub journal: Journal,
    pub raw: RawLog,
    pub vault: crate::secrets::Vault,
    pub srv: Srv,
}

pub fn read(name: &str) -> String {
    use std::io::Read;
    let mut text = String::new();
    let path = format!("{}/tests/data/{name}.json.gz", env!("CARGO_MANIFEST_DIR"));
    flate2::read::GzDecoder::new(std::fs::File::open(path).unwrap()).read_to_string(&mut text).unwrap();
    text
}

pub fn json_of(name: &str) -> Value {
    serde_json::from_str(&read(name)).unwrap()
}

pub async fn env(name: &str) -> Env {
    let p = std::env::temp_dir().join(format!("arb-751-contract-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    let db = Db::open(&p.join("t.sqlite")).unwrap();
    let journal = Journal::new(db.clone(), tokio::sync::broadcast::channel(8).0);
    let settings = Store::load(db, tokio::sync::broadcast::channel(8).0, journal.clone()).await.unwrap();
    let srv = Srv::default();
    let answer = async |State(s): State<Srv>, OriginalUri(uri): OriginalUri| {
        let mut x = s.0.lock().unwrap();
        (x.1, x.2) = (uri.to_string(), Some(Utc::now()));
        ([("content-type", "application/json")], x.0.clone())
    };
    let app = axum::Router::new().fallback(answer).with_state(srv.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    for (n, v) in [("http.timeout_ms", 5000), ("http.body_idle_ms", 5000), ("http.total_ms", 10000), ("http.max_body_bytes", 10_000_000)] {
        settings.set(n, Scope::Global, Some(json!(v)), "тест").await.unwrap();
    }
    for (x, depth) in DEPTH {
        for (n, v) in [("venue.rest_url", json!(url)), ("venue.quote_asset", json!("USDT")), ("venue.depth_levels", json!(depth))] {
            settings.set(n, Scope::Venue(x.into()), Some(v), "тест").await.unwrap();
        }
    }
    for x in ["gate", "binance"] {
        settings.set("venue.fee_deduction", Scope::Venue(x.into()), Some(json!("coin")), "тест").await.unwrap();
    }
    settings.set("venue.symbols_refresh_s", Scope::Venue("xt".into()), Some(json!(3600)), "тест").await.unwrap();
    let raw = RawLog::start(p.join("raw"), settings.clone());
    Env { settings, journal, raw, vault: crate::secrets::Vault::locked(p.join("secrets.enc")), srv }
}

/// venue.depth_levels на боте владельца 28.12.2026.
const DEPTH: [(&str, u64); 14] = [
    ("binance", 20), ("bingx", 100), ("bitget", 15), ("bybit", 1000), ("coinex", 50), ("gate", 100), ("htx", 20),
    ("kraken", 1000), ("kucoin", 50), ("mexc", 20), ("okx", 400), ("phemex", 30), ("poloniex", 20), ("xt", 50),
];
