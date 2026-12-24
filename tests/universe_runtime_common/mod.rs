//! Файл: tests/universe_runtime_common/mod.rs
//! Что делает: общее для тестов среды вселенной (решение 640-а): настройки сцены, ожидание, занятые потоки вселенной, узел-заглушка,
//! который первый запрос метода оставляет без ответа. Моков кода бота нет.
//! Кто вызывает: tests/{universe_runtime_640, universe_runtime_late_640}.rs. От чего зависит: axum, arb::venues::bsc_dex.
#![allow(dead_code)]

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::{Json, Router, routing::post};
use chrono::Utc;
use serde_json::{Value, json};
use tokio::runtime::Handle;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;

/// Потоков у среды вселенной.
pub const THREADS: usize = 2;

/// Адрес Multicall3 из записи: цель вызова aggregate3. Паника — записи нет.
pub fn recorded_multicall() -> String {
    let text = std::fs::read_to_string("tests/data/node_calls_2026-10-24.json").unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    let is = |c: &&Value| c["name"].as_str().unwrap().contains("aggregate3");
    let call = v["calls"].as_array().unwrap().iter().find(is).unwrap();
    call["params"][0]["to"].as_str().unwrap().to_string()
}

/// Настройки площадки сцены. Паника — значение не принято.
pub async fn set(p: &Parts, rows: &[(&str, Value)]) {
    for (n, v) in rows {
        let at = Scope::Venue(p.ctx.place.id.into());
        p.ctx.settings.set(n, at, Some(v.clone()), "тест").await.unwrap_or_else(|e| panic!("{n}: {e}"));
    }
}

/// Настройки всей системы. Паника — значение не принято.
pub async fn global(p: &Parts, rows: &[(&str, Value)]) {
    for (n, v) in rows {
        p.ctx.settings.set(n, Scope::Global, Some(v.clone()), "тест").await.unwrap_or_else(|e| panic!("{n}: {e}"));
    }
}

/// Ждать условия до 10 с. Паника — не дождались.
pub async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..1000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались за 10 с: {what}");
}

/// Занимает все потоки вселенной, пока не отпустят. Возвращает: «отпустить».
pub async fn occupy(own: &Handle) -> Arc<AtomicBool> {
    let (free, busy) = (Arc::new(AtomicBool::new(false)), Arc::new(AtomicUsize::new(0)));
    for _ in 0..THREADS {
        let (free, busy) = (free.clone(), busy.clone());
        own.spawn(async move {
            busy.fetch_add(1, Ordering::SeqCst);
            while !free.load(Ordering::SeqCst) {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
    }
    until("потоки вселенной заняты", || busy.load(Ordering::SeqCst) == THREADS).await;
    free
}

/// Узел, который первый запрос каждого метода из `hang` не отвечает никогда. Возвращает: адрес, что уже зависло.
pub async fn node(hang: &'static [&'static str]) -> (String, Arc<Mutex<HashSet<String>>>) {
    let seen: Arc<Mutex<HashSet<String>>> = Default::default();
    let known = seen.clone();
    let reply = move |Json(b): Json<Value>| {
        let m = b["method"].as_str().unwrap_or_default().to_string();
        let stuck = hang.contains(&m.as_str()) && known.lock().unwrap().insert(m.clone());
        async move {
            if stuck {
                std::future::pending::<()>().await;
            }
            let r = match m.as_str() {
                "eth_chainId" => json!("0x1"), // Спрашивают только у Ethereum: у BSC с моделью legacy сверки сети нет.
                "eth_gasPrice" => json!("0x3b9aca00"),
                "eth_getBlockByNumber" => json!({"hash": format!("{:#066x}", 1), "timestamp": format!("{:#x}", Utc::now().timestamp())}),
                _ => Value::Null,
            };
            Json(json!({"jsonrpc": "2.0", "id": b["id"], "result": r}))
        }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
    (url, seen)
}
