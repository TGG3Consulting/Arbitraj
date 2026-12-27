//! Файл: tests/bingx_rate_common/mod.rs
//! Что делает: стенд решения 684 — окружение адаптера BingX (SQLite во временной папке, ключи «k» / «s») и локальный
//! HTTP-сервер с заданными ответами. Тексты ошибок записаны (журнал бота 04.12 и 26.12.2026; тела ответов целиком не
//! записаны), HTTP-статус и Retry-After задаёт тест — проверка механизма.
//! Кто вызывает: tests/bingx_rate_block_684.rs, tests/bingx_rate_venue_684.rs.
#![allow(dead_code)]

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arb::gateway::errors::GatewayResult;
use arb::secrets::crypto::KdfParams;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::{Journal, Level};
use arb::storage::raw_log::RawLog;
use arb::venues::bingx::errors::Op;
use arb::venues::bingx::{ctx::Ctx, rest};
use reqwest::Method;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use zeroize::Zeroizing;

/// Записанный текст без метки (04.12.2026, id 26462316).
pub const NO_MARK: &str = r#"{"code":100410,"msg":"rate limited"}"#;
pub const EMPTY: &str = r#"{"code":0,"msg":"","data":{}}"#;
/// Поля ответа — таблица «Query Commission Rate» документации (spot-trade/api-reference.md).
pub const RATES_DOC: &str = r#"{"code":0,"msg":"","data":{"symbol":"CAKE-USDT","makerCommissionRate":"0.001","takerCommissionRate":"0.001"}}"#;
pub const NEW: &str = include_str!("../data/bingx_100410_2026-12-26/journal.jsonl");
pub const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};

/// Ответ сервера: (статус, Retry-After, тело).
pub type Answer = (u16, Option<u64>, String);

/// Локальный сервер: ответы по путям (очередь, последний повторяется) и принятые строки запроса.
#[derive(Clone, Default)]
pub struct Server {
    pub plan: Arc<Mutex<HashMap<&'static str, Vec<Answer>>>>,
    pub seen: Arc<Mutex<Vec<String>>>,
    /// Тела запросов POST по порядку прихода.
    pub bodies: Arc<Mutex<Vec<String>>>,
}

impl Server {
    /// Ответы пути по порядку.
    pub fn on(&self, path: &'static str, answers: Vec<Answer>) {
        self.plan.lock().unwrap().insert(path, answers);
    }

    /// Строки запроса (путь?параметры), пришедшие на путь.
    pub fn of(&self, path: &str) -> Vec<String> {
        let all = self.seen.lock().unwrap();
        all.iter()
            .filter(|u| u.split('?').next() == Some(path))
            .cloned()
            .collect()
    }

    /// Ответ на строку запроса.
    pub fn answer(&self, uri: &str) -> Answer {
        self.seen.lock().unwrap().push(uri.to_string());
        let path = uri.split('?').next().unwrap_or("");
        let mut plan = self.plan.lock().unwrap();
        match plan.get_mut(path) {
            Some(q) if q.len() > 1 => q.remove(0),
            Some(q) => q[0].clone(),
            None => (404, None, "{}".into()),
        }
    }

    /// Запуск. Возвращает адрес.
    pub async fn start(&self) -> String {
        let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = format!("http://{}", l.local_addr().unwrap());
        let me = self.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let me = me.clone();
                tokio::spawn(async move {
                    let mut buf = vec![0u8; 16 * 1024];
                    let mut k = s.read(&mut buf).await.unwrap_or(0);
                    let mut head = String::from_utf8_lossy(&buf[..k]).to_string();
                    // Тело может прийти отдельным куском.
                    while missing(&head) {
                        let n = s.read(&mut buf[k..]).await.unwrap_or(0);
                        if n == 0 {
                            break;
                        }
                        k += n;
                        head = String::from_utf8_lossy(&buf[..k]).to_string();
                    }
                    if let Some((_, body)) = head.split_once("\r\n\r\n").filter(|x| !x.1.is_empty()) {
                        me.bodies.lock().unwrap().push(body.to_string());
                    }
                    let uri = head.split_whitespace().nth(1).unwrap_or("").to_string();
                    let (code, after, body) = me.answer(&uri);
                    let extra = after.map_or(String::new(), |s| format!("retry-after: {s}\r\n"));
                    let r = format!(
                        "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\n{extra}content-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = s.write_all(r.as_bytes()).await;
                });
            }
        });
        addr
    }
}

/// Пришли не все байты запроса: заголовки не кончились или тело короче Content-Length.
fn missing(text: &str) -> bool {
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return !text.is_empty();
    };
    let head = head.to_ascii_lowercase();
    let len = head.lines().find_map(|l| l.strip_prefix("content-length:")?.trim().parse::<usize>().ok());
    len.is_some_and(|n| body.len() < n)
}

/// Окружение адаптера BingX на SQLite во временной папке, ключи «k» / «s». venue.fee_retry_s не задана.
pub async fn start(name: &str) -> (Ctx, Server) {
    let d = std::env::temp_dir().join(format!("arb-bingx-684-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let server = Server::default();
    let url = server.start().await;
    let g = |k: &str, v: Value| (k.to_string(), Scope::Global, v);
    let b = |k: &str, v: Value| (k.to_string(), Scope::Venue("bingx".into()), v);
    for (k, sc, v) in [
        g("http.timeout_ms", json!(5000)),
        g("http.body_idle_ms", json!(5000)),
        g("http.total_ms", json!(10000)),
        g("http.max_body_bytes", json!(1_000_000)),
        b("venue.rest_url", json!(url)),
        b("venue.recv_window_ms", json!(5000)),
        b("venue.order_poll_ms", json!(50)),
        b("venue.order_final_wait_ms", json!(300)),
        b("venue.fee_cache_s", json!(3600)),
        b("venue.withdraw_wallet_type", json!(4)),
        b("venue.fee_requests_per_sec", json!(2)),
    ] {
        settings.set(&k, sc, Some(v), "тест").await.unwrap();
    }
    let vault = arb::secrets::Vault::locked(d.join("secrets.enc"));
    vault.create(pw(), KDF).await.unwrap();
    for (n, v) in [("bingx.api_key", "k"), ("bingx.api_secret", "s")] {
        let v = Some(Zeroizing::new(v.to_string()));
        vault.change(pw(), n, v, KDF).await.unwrap();
    }
    let ctx = Ctx {
        settings: settings.clone(),
        vault,
        http: reqwest::Client::new(),
        journal,
        raw: RawLog::start(d.join("raw"), settings),
        taps: Default::default(),
    };
    (ctx, server)
}

pub fn pw() -> Zeroizing<String> {
    Zeroizing::new("pw".to_string())
}

/// Обёртка {code, msg} с записанным новым текстом (id строки файла).
pub fn recorded(id: u64) -> String {
    let row = NEW
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap())
        .find(|r| r["id"] == id)
        .unwrap();
    json!({ "code": 100410, "msg": row["message"] }).to_string()
}

pub async fn get(ctx: &Ctx, path: &str) -> GatewayResult<Value> {
    rest::signed(ctx, Method::GET, path, vec![], Op::Other).await
}

/// Тексты записей Warn о лимите в журнале.
pub async fn warned(ctx: &Ctx) -> Vec<String> {
    let all = ctx.journal.list(500, None).await.unwrap();
    all.into_iter()
        .filter(|e| e.kind == "venue.rate_limit" && e.level == Level::Warn)
        .map(|e| e.message)
        .collect()
}

/// Ждёт условие не дольше 20 с.
pub async fn until(ok: impl Fn() -> bool) {
    for _ in 0..2_000 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались");
}
