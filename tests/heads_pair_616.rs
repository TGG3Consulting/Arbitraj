//! Файл: tests/heads_pair_616.rs
//! Что делает: решение 616 (Ф1, тревога головы вселенной; node/head_poll.rs) на записи блоков BSC 24.10.2026
//! (tests/data/live_2026-10-24/heads.json — номера и время прихода): локальный узел отдаёт записанные номера в записанном
//! темпе и считает запросы eth_blockNumber. Проверяет:
//! - Площадка ведёт (run_lead) — голова вселенной узел не опрашивает: запросов столько, сколько кругов у одной головы;
//!   номер и время прихода у обеих одни;
//! - ведущая снята — голова вселенной со следующего круга опрашивает сама и растёт дальше;
//! - своя голова вселенной вне П: узел встал — «блок не растёт» в канал ядра, номер вырос — отбой, по одному разу.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (ctx), arb::venues::bsc_dex::parts.

mod route_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

use arb::gateway::events::MarketEvent;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;

/// Узел записи: счётчик запросов номера и «встал» (отдаёт номер, на котором остановлен).
#[derive(Clone, Default)]
struct Node {
    asked: Arc<AtomicUsize>,
    stuck: Arc<AtomicBool>,
    last: Arc<AtomicUsize>,
}

impl Node {
    /// Номер блока записи в этот миг. Ошибок нет.
    fn number(&self, first: &[(i64, usize)], from: Instant) -> usize {
        if !self.stuck.load(Ordering::SeqCst) {
            let at = first[0].0 + from.elapsed().as_millis() as i64;
            let n = first.iter().take_while(|(t, _)| *t <= at).last().unwrap().1;
            self.last.store(n, Ordering::SeqCst);
        }
        self.last.load(Ordering::SeqCst)
    }

    /// Один запрос JSON-RPC. Ошибок нет: соединение закрыто раньше — ничего.
    async fn answer(self, mut c: TcpStream, first: Arc<Vec<(i64, usize)>>, from: Instant) {
        let (mut got, mut buf) = (Vec::new(), [0u8; 4096]);
        let ask: Value = loop {
            let Ok(k @ 1..) = c.read(&mut buf).await else { return };
            got.extend_from_slice(&buf[..k]);
            let text = String::from_utf8_lossy(&got).to_string();
            if let Some(v) = text.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str(b).ok()) {
                break v;
            }
        };
        assert_eq!(ask["method"], "eth_blockNumber", "других запросов у опроса нет: {ask}");
        self.asked.fetch_add(1, Ordering::SeqCst);
        let n = self.number(&first, from);
        let body = json!({"jsonrpc": "2.0", "id": ask["id"], "result": format!("{n:#x}")}).to_string();
        let head = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
        let _ = c.write_all((head + &body).as_bytes()).await;
    }
}

/// Узел записи и площадка с ним: опрос раз в 100 мс. Ошибок нет (паника теста).
async fn start() -> (Node, Parts) {
    let raw = std::fs::read_to_string("tests/data/live_2026-10-24/heads.json").unwrap();
    let rec: Value = serde_json::from_str(&raw).unwrap();
    let pair = |x: &Value| (x[0].as_i64().unwrap(), x[1].as_u64().unwrap() as usize);
    let first: Arc<Vec<(i64, usize)>> = Arc::new(rec["first"].as_array().unwrap().iter().map(pair).collect());
    let node = Node::default();
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let (n, from) = (node.clone(), Instant::now());
    tokio::spawn(async move {
        while let Ok((c, _)) = l.accept().await {
            tokio::spawn(n.clone().answer(c, first.clone(), from));
        }
    });
    let p = Parts::new(route_common::ctx().await);
    for (name, v) in [("http.timeout_ms", 5000), ("http.body_idle_ms", 5000), ("http.total_ms", 10_000), ("http.max_body_bytes", 1_000_000)] {
        p.ctx.settings.set(name, Scope::Global, Some(json!(v)), "тест").await.unwrap();
    }
    for (name, v) in [
        ("bsc.node_http_url", json!(url)),
        ("bsc.blocks_poll_ms", json!(100)),
        ("feed.stale_after_ms", json!(60_000)),
    ] {
        set(&p, name, v).await;
    }
    (node, p)
}

async fn set(p: &Parts, name: &str, v: Value) {
    let at = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set(name, at, Some(v), "тест").await.unwrap();
}

/// Ждёт, пока `ok` не станет верным (до 10 с). Ошибок нет (паника теста).
async fn until(what: &str, ok: impl Fn() -> bool) {
    for _ in 0..500 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("не дождались: {what}");
}

#[tokio::test]
async fn one_poll_for_both_heads_and_takeover() {
    let (node, p) = start().await;
    let u = p.universe();
    let num = |h: &arb::venues::bsc_dex::node::heads::Heads| h.latest().map_or(0, |x| x.number);
    let lead = tokio::spawn(p.heads.clone().run_lead(p.ctx.clone()));
    until("ведущая опросила узел", || num(&p.heads) > 0).await;
    let follow = tokio::spawn(u.heads.clone().run(p.service_ctx()));
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (n0, t0) = (node.asked.load(Ordering::SeqCst), Instant::now());
    tokio::time::sleep(Duration::from_secs(2)).await;
    let (asked, rounds) = (node.asked.load(Ordering::SeqCst) - n0, t0.elapsed().as_millis() as usize / 100);
    assert!(asked <= rounds + 2, "запросов {asked} за {rounds} кругов одной головы");
    assert!(num(&u.heads) > 0, "голова вселенной идёт за ведущей");
    until("номера сошлись", || {
        let (a, b) = (p.heads.latest(), u.heads.latest());
        a.is_some() && a == b
    })
    .await;

    // Площадка ушла из П: опрашивает голова вселенной.
    lead.abort();
    let _ = lead.await;
    let (was, stood) = (num(&u.heads), num(&p.heads));
    until("голова вселенной растёт сама", || num(&u.heads) > was).await;
    assert_eq!(num(&p.heads), stood, "голова Площадки без задачи не подделывается");
    follow.abort();
}

#[tokio::test]
async fn own_universe_head_tells_stall_and_resume() {
    let (node, p) = start().await;
    set(&p, "bsc.node_stall_alert_s", json!(1)).await;
    let (tx, mut rx) = mpsc::channel::<MarketEvent>(16);
    p.heads.stall.set_out(tx);
    let u = p.universe();
    let run = tokio::spawn(u.heads.clone().run(p.service_ctx()));
    until("первая голова", || u.heads.latest().is_some()).await;
    let mut code = async || loop {
        let ev = tokio::time::timeout(Duration::from_secs(10), rx.recv()).await.expect("событие").unwrap();
        if let MarketEvent::Notice { code, .. } = ev {
            return code;
        }
    };
    node.stuck.store(true, Ordering::SeqCst);
    assert_eq!(code().await, "dex.node_stalled");
    node.stuck.store(false, Ordering::SeqCst);
    assert_eq!(code().await, "dex.node_resumed");
    run.abort();
}
