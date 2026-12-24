//! Файл: tests/universe_rate_review_640.rs
//! Что делает: решение 640-б, 8 — массовое засыпание: пары записи r11 подключены глубокими (как без курса) пачками по 1000, курс WETH сменился
//! на шаг (условный обмен), и владелец графа вселенной дал сигнал. Каждая пачка пересматривает свои пулы (pools/depth_review.rs):
//! - пачки идут по одной: запросы их соединений на узле не перемешаны;
//! - каждая сменила подписки один раз — новая «все события», новая «только ликвидность», отписка от прежней;
//! - мелкие спят, глубокие слушаются; узел HTTP не спрошен ни разу (его адреса в сцене нет).
//!
//! Узел WebSocket — заглушка: отвечает на сверку сети, подписку и отписку и помнит, какое соединение что просило.
//! Кто вызывает: cargo test. От чего зависит: tests/universe_rate_common, axum (ws), arb::venues::bsc_dex::pools.

mod route_common;
mod universe_rate_common;

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::ws::{Message, WebSocketUpgrade};
use axum::{Router, routing::get};
use serde_json::{Value, json};
use tokio::sync::mpsc;

use arb::venues::bsc_dex::pools::admit::Members;
use arb::venues::bsc_dex::pools::depth_review::Review;
use arb::venues::bsc_dex::pools::discover::Found;
use arb::venues::bsc_dex::pools::group::{Group, Topics};
use arb::venues::bsc_dex::pools::listen::Pools;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::session_lanes::EventLanes;
use arb::venues::bsc_dex::pools::universe_pools;
use universe_rate_common::{WETH, WETH_USDT, scene, set, swap};

/// Запросы узлу по порядку: (номер соединения, метод).
type Asked = Arc<Mutex<Vec<(usize, String)>>>;

/// Узел WebSocket. Возвращает: адрес и журнал запросов.
async fn node() -> (String, Asked) {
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

fn found(e: &Entry) -> (Found, String) {
    let p = &e.pool;
    let f = Found {
        family: e.family, reference: p.reference.clone(), token0: p.token0, token1: p.token1, coin: e.coin,
        fee_pips: None, tick_spacing: None, bin_step: None, key: None, hooks: None,
    };
    (f, e.ticker.clone())
}

/// Ждать условия до 60 с. Паника — не дождались.
async fn until(what: &str, f: impl Fn() -> bool) {
    for _ in 0..6000 {
        if f() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались за 60 с: {what}");
}

/// Пачка: подписана на все события своих пулов. Возвращает: соединение, пулы, пересмотр.
async fn batch(p: &Pools, n: usize, list: &[Entry]) -> (Group, Members, Review) {
    let mut g = Group::open(p, &format!("пачка {n}")).await.unwrap();
    let m = Members { pools: list.iter().map(found).collect(), deep: vec![true; list.len()], missing: Vec::new(), abandoned: Vec::new(), loaded: true };
    g.set(&m.pools, (0..list.len()).collect(), Topics::Full).await.unwrap();
    (g, m, Review::new(p))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn batches_fall_asleep_one_by_one_and_resubscribe_once() {
    let s = scene(true).await;
    let (url, asked) = node().await;
    for (n, v) in [("bsc.node_ws_url", json!(url)), ("bsc.pool_events_source", json!("ws")), ("venue.ws_silence_ms", json!(600_000))] {
        set(&s.p, n, v).await;
    }
    let (out, _events) = mpsc::channel(4096);
    let p = universe_pools::build(&s.p, &s.u, out, None);
    until("граф вселенной построен", || s.generation(WETH) != 0 && s.u.reg.graph_cache().bg().load().is_some()).await;

    let list: Vec<Entry> = s.u.reg.snapshot().iter().map(|e| (**e).clone()).collect();
    let mut all = Vec::new();
    for (n, part) in list.chunks(1000).enumerate() {
        all.push(batch(&p, n, part).await);
    }
    let packs = all.len();
    assert_eq!((packs, asked.lock().unwrap().len()), (7, 7), "у каждой пачки одна подписка");
    asked.lock().unwrap().clear();

    swap(&s.u.reg, &WETH_USDT, 200);
    let work = all.into_iter().map(|(mut g, mut m, mut r)| {
        let p = p.clone();
        tokio::spawn(async move {
            let one = r.turn(&p).await;
            let done = r.run(&p, &mut g, &mut m, &mut EventLanes::new()).await;
            assert!(done.is_ok(), "пересмотр прерван");
            drop(one);
            (g, m)
        })
    });
    let mut kept = Vec::new();
    for w in work.collect::<Vec<_>>() {
        kept.push(tokio::time::timeout(Duration::from_secs(120), w).await.expect("пачка не дождалась очереди").unwrap());
    }

    let log = asked.lock().unwrap().clone();
    let mut order: Vec<usize> = log.iter().map(|a| a.0).collect();
    order.dedup();
    assert_eq!(order.len(), packs, "запросы пачек перемешаны: {order:?}");
    for (conn, (g, _)) in kept.iter().enumerate() {
        let mine: Vec<&str> = log.iter().filter(|a| a.0 == conn).map(|a| a.1.as_str()).collect();
        assert_eq!(mine, ["eth_subscribe", "eth_unsubscribe", "eth_subscribe"], "пачка {conn}");
        assert!(g.full.is_some() && g.liquidity.is_some());
    }
    assert_eq!(s.u.reg.depth().held().load().subs(), packs as u64);
    let (mut asleep, mut awake) = (0, 0);
    for (_, m) in &kept {
        for ((f, _), deep) in m.pools.iter().zip(&m.deep) {
            assert_eq!(s.u.reg.entry(&f.reference).unwrap().asleep, !deep);
            if *deep { awake += 1 } else { asleep += 1 }
        }
    }
    assert!(asleep > 1000 && awake > 100, "спит {asleep}, слушается {awake}");
}
