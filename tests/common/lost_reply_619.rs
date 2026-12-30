//! Файл: tests/common/lost_reply_619.rs
//! Что делает: решение 619 — окружение тестов «ответ биржи потерян»: локальный сервер с ответами по началу строки запроса
//! (нет ответа — соединение рвётся после приёма запроса) и настоящие Store, Vault, Journal, RawLog для Ctx площадки.
//! Записанных ответов на эти запросы в репозитории нет: вид ответов — из документации бирж (ссылки — в resolve.rs каждой
//! площадки), числа — параметры теста.
//! Решение 662: ответ по началу строки И куску запроса (on_has: LIMIT или MARKET в теле), смена ответа после запроса (after).
//! Кто вызывает: tests/own_order_619.rs, tests/own_withdraw_619.rs, tests/phemex_withdraw_page_619.rs, tests/limits_*_662.rs.
//! От чего зависит: arb::{settings, secrets, storage}, tokio. allow(dead_code): каждому тесту нужна своя часть.

#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use arb::secrets::{Vault, crypto::KdfParams};
use arb::settings::{store::Store, value::Scope};
use arb::storage::{db::Db, journal::Journal, raw_log::RawLog};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::broadcast;
use zeroize::Zeroizing;

/// Ответ сервера: статус и тело; None — соединение закрыто без ответа.
type Reply = Option<(u16, Value)>;

/// Смена ответа: (начало, кусок) запроса, после которого действует (начало, ответ).
type Later = (String, String, String, Reply);

/// Локальная «биржа»: ответы по началу строки «МЕТОД /путь…», журнал запросов (строка запроса и тело).
#[derive(Clone, Default)]
pub struct Srv {
    routes: Arc<Mutex<Vec<(String, String, Reply)>>>,
    later: Arc<Mutex<Vec<Later>>>,
    log: Arc<Mutex<Vec<String>>>,
    /// Заголовки тех же запросов, по порядку.
    heads: Arc<Mutex<Vec<String>>>,
}

impl Srv {
    /// Ответ на запросы с таким началом; последний заданный важнее.
    pub fn on(&self, start: &str, reply: Reply) {
        self.on_has(start, "", reply);
    }

    /// Ответ на запросы с таким началом, где есть кусок has; последний заданный важнее.
    pub fn on_has(&self, start: &str, has: &str, reply: Reply) {
        self.routes.lock().unwrap().insert(0, (start.to_string(), has.to_string(), reply));
    }

    /// После запроса с началом start и куском has запросы с началом then получают новый ответ.
    pub fn after(&self, start: &str, has: &str, then: &str, reply: Reply) {
        self.later.lock().unwrap().push((start.to_string(), has.to_string(), then.to_string(), reply));
    }

    /// Все запросы с таким началом по порядку: строка запроса и тело.
    pub fn all(&self, start: &str) -> Vec<String> {
        self.log.lock().unwrap().iter().filter(|l| l.starts_with(start)).cloned().collect()
    }

    /// Сколько было запросов с таким началом.
    pub fn hits(&self, start: &str) -> usize {
        self.log.lock().unwrap().iter().filter(|l| l.starts_with(start)).count()
    }

    /// Последний запрос с таким началом: строка запроса и тело.
    pub fn last(&self, start: &str) -> String {
        self.log.lock().unwrap().iter().rev().find(|l| l.starts_with(start)).cloned().unwrap_or_default()
    }

    /// Заголовок name у каждого запроса с таким началом, по порядку.
    pub fn heads(&self, start: &str, name: &str) -> Vec<Option<String>> {
        let (log, heads) = (self.log.lock().unwrap(), self.heads.lock().unwrap());
        let one = |h: &String| {
            let mut all = h.lines().filter_map(|l| l.split_once(':'));
            all.find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.trim().to_string())
        };
        log.iter().zip(heads.iter()).filter(|(l, _)| l.starts_with(start)).map(|(_, h)| one(h)).collect()
    }

    /// Все запросы по порядку: строка запроса с заголовками и тело.
    pub fn frames(&self) -> Vec<(String, String)> {
        let (log, heads) = (self.log.lock().unwrap(), self.heads.lock().unwrap());
        let body = |l: &String, h: &String| l[h.lines().next().unwrap_or_default().len() + 1..].to_string();
        log.iter().zip(heads.iter()).map(|(l, h)| (h.clone(), body(l, h))).collect()
    }

    async fn answer(self, mut s: TcpStream) {
        let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
        let (whole, head) = loop {
            let text = String::from_utf8_lossy(&got).to_string();
            if let Some((head, body)) = text.split_once("\r\n\r\n") {
                let len = head.lines().filter_map(|l| l.split_once(':'));
                let len = len.filter(|(k, _)| k.eq_ignore_ascii_case("content-length"));
                let len: usize = len.filter_map(|(_, v)| v.trim().parse().ok()).next().unwrap_or(0);
                if body.len() >= len {
                    break (format!("{} {body}", head.lines().next().unwrap_or_default()), head.to_string());
                }
            }
            match s.read(&mut buf).await {
                Ok(n) if n > 0 => got.extend_from_slice(&buf[..n]),
                _ => return,
            }
        };
        {
            let mut log = self.log.lock().unwrap();
            log.push(whole.clone());
            self.heads.lock().unwrap().push(head);
        }
        let routes = self.routes.lock().unwrap().clone();
        let hit = |p: &str, has: &str| whole.starts_with(p) && whole.contains(has);
        let reply = routes.into_iter().find(|(p, has, _)| hit(p, has));
        let later = self.later.lock().unwrap().clone();
        for (_, _, then, r) in later.into_iter().filter(|(p, has, _, _)| hit(p, has)) {
            self.on(&then, r);
        }
        let Some((status, body)) = reply.map_or(Some((404, json!({}))), |(_, _, r)| r) else {
            return;
        };
        let body = body.to_string();
        let r = format!(
            "HTTP/1.1 {status} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = s.write_all(r.as_bytes()).await;
    }
}

/// Части Ctx площадки и её «биржа».
pub struct Env {
    pub settings: Store,
    pub vault: Vault,
    pub journal: Journal,
    pub raw: RawLog,
    pub srv: Srv,
    pub db: Db,
    pub changes: broadcast::Sender<arb::settings::live::Change>,
    pub dir: std::path::PathBuf,
}

/// Окружение площадки. Принимает: имя теста, ID площадки, её секреты, настройки площадки сверх общих.
pub async fn env(test: &str, venue: &str, secrets: &[(&'static str, &str)], extra: &[(&'static str, Value)]) -> Env {
    let d = std::env::temp_dir().join(format!("arb-619-{test}-{venue}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db.clone(), changes.clone(), journal.clone()).await.unwrap();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let srv = Srv::default();
    let one = srv.clone();
    tokio::spawn(async move {
        while let Ok((s, _)) = l.accept().await {
            tokio::spawn(one.clone().answer(s));
        }
    });
    for (k, v) in [("http.timeout_ms", 5000), ("http.body_idle_ms", 5000), ("http.total_ms", 10000), ("http.max_body_bytes", 1_000_000)] {
        settings.set(k, Scope::Global, Some(json!(v)), "тест").await.unwrap();
    }
    let common = [
        ("venue.rest_url", json!(url)),
        ("venue.quote_asset", json!("USDT")),
        ("venue.order_poll_ms", json!(10)),
        ("venue.order_final_wait_ms", json!(20)),
        ("venue.symbols_refresh_s", json!(3600)),
    ];
    for (k, v) in common.into_iter().chain(extra.iter().cloned()) {
        settings.set(k, Scope::Venue(venue.into()), Some(v), "тест").await.unwrap();
    }
    let vault = Vault::locked(d.join("secrets.enc"));
    let kdf = KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 };
    let pw = || Zeroizing::new("pw".to_string());
    vault.create(pw(), kdf).await.unwrap();
    for (n, v) in secrets {
        vault.change(pw(), n, Some(Zeroizing::new(v.to_string())), kdf).await.unwrap();
    }
    let raw = RawLog::start(d.join("raw"), settings.clone());
    Env { settings, vault, journal, raw, srv, db, changes, dir: d }
}

/// Ctx площадки из окружения; лишние поля Ctx — в конце.
#[macro_export]
macro_rules! ctx_619 {
    ($venue:ident, $e:expr $(, $f:ident)*) => {
        arb::venues::$venue::ctx::Ctx {
            settings: $e.settings.clone(),
            vault: $e.vault.clone(),
            http: reqwest::Client::new(),
            journal: $e.journal.clone(),
            raw: $e.raw.clone(),
            $($f: Default::default(),)*
        }
    };
}
