//! Файл: tests/universe_batch_common/mod.rs
//! Что делает: пачка пулов вселенной на узле WebSocket — общее для тестов пересмотра пачек (вынесено из
//! universe_rate_review_640.rs). Узел — заглушка: отвечает на сверку сети, номер блока (BLOCK), подписку и отписку и помнит, какое
//! соединение что просило.
//! Кто вызывает: tests/{universe_rate_review_640, universe_thin_669}.rs. От чего зависит: axum (ws), arb::venues::bsc_dex::pools.
#![allow(dead_code)]

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::{Router, routing::get};
use serde_json::{Value, json};

use arb::venues::bsc_dex::pools::admit::Members;
use arb::venues::bsc_dex::pools::depth_review::Review;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::group::{Group, Topics};
use arb::venues::bsc_dex::pools::listen::Pools;
use arb::venues::bsc_dex::pools::registry::Entry;

/// Блок, на котором стоит узел.
pub const BLOCK: u64 = 7;

/// Запросы узлу по порядку: (номер соединения, метод).
pub type Asked = Arc<Mutex<Vec<(usize, String)>>>;

/// Узел WebSocket. Возвращает: адрес и журнал запросов.
pub async fn node() -> (String, Asked) {
    let asked: Asked = Arc::default();
    let (log, next) = (asked.clone(), Arc::new(AtomicUsize::new(0)));
    let serve = move |up: WebSocketUpgrade| {
        let (log, conn) = (log.clone(), next.fetch_add(1, Ordering::SeqCst));
        async move {
            up.on_upgrade(move |mut ws| async move {
                let mut subs = 0;
                while let Some(Ok(m)) = ws.recv().await {
                    let Message::Text(t) = m else { continue };
                    let v: Value = serde_json::from_str(t.as_str()).unwrap();
                    let method = v["method"].as_str().unwrap().to_string();
                    if method == "eth_chainId" {
                        // Сверка сети при открытии соединения (node/ws.rs connect) — в журнал запросов пачки не идёт.
                        let text = json!({"jsonrpc": "2.0", "id": v["id"], "result": "0x1"}).to_string();
                        ws.send(Message::Text(text.into())).await.unwrap();
                        continue;
                    }
                    let r = if method == "eth_subscribe" {
                        subs += 1;
                        json!(format!("0x{conn:x}0{subs:x}"))
                    } else if method == "eth_blockNumber" {
                        json!(format!("0x{BLOCK:x}"))
                    } else {
                        json!(true)
                    };
                    log.lock().unwrap().push((conn, method));
                    let text = json!({"jsonrpc": "2.0", "id": v["id"], "result": r}).to_string();
                    if ws.send(Message::Text(text.into())).await.is_err() {
                        return;
                    }
                }
            })
        }
    };
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", get(serve))).await.unwrap() });
    (url, asked)
}

pub fn found(e: &Entry) -> (Found, String) {
    let p = &e.pool;
    let f = Found {
        family: e.family,
        reference: p.reference.clone(),
        token0: p.token0,
        token1: p.token1,
        coin: e.coin,
        fee_pips: None,
        tick_spacing: None,
        bin_step: None,
        key: None,
        hooks: None,
    };
    (f, e.ticker.clone())
}

/// Ждать условия до 60 с. Паника — не дождались.
pub async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..6000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались за 60 с: {what}");
}

/// Пачка: подписана на все события своих пулов. Возвращает: соединение, пулы, пересмотр.
pub async fn batch(p: &Pools, n: usize, list: &[Entry]) -> (Group, Members, Review) {
    let mut g = Group::open(p, &format!("пачка {n}")).await.unwrap();
    let m = Members {
        pools: list.iter().map(found).collect(),
        deep: vec![true; list.len()],
        missing: Vec::new(),
        abandoned: Vec::new(),
        loaded: true,
    };
    g.set(&m.pools, (0..list.len()).collect(), Topics::Full).await.unwrap();
    (g, m, Review::new(p))
}
