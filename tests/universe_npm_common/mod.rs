//! Файл: tests/universe_npm_common/mod.rs
//! Что делает: узел записи полного обхода менеджера Camelot V4 (Arbitrum, 2820 номеров, 40 пулов —
//! tests/data/universe_npm_2026-12-24/arbitrum_camelot_v4_full.json.gz) и площадка с одной этой DEX: aggregate3 отвечает
//! только записанным (нет в записи — паника), считает вызовы внутри пачек и помнит их (Seen). Остатки пулов — запись
//! arbitrum_camelot_v4_balances.json.gz того же дня.
//! Кто вызывает: tests/universe_npm_616.rs, tests/universe_old_616.rs, tests/universe_queue_616.rs.
//! От чего зависит: tests/route_common (ctx — подключает вызывающий), arb::venues::bsc_dex::parts.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use alloy::sol_types::SolCall;
use alloy_primitives::Bytes;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc};
use tokio::time::timeout;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::{universe_import, universe_store::UniPool, universe_wave2::Fails, universe_waves::Cfg};

pub const DIR: &str = "tests/data/universe_npm_2026-12-24";
pub const MC: &str = "0xcA11bde05977b3631167028862bE2a173976CA11";

alloy::sol! {
    struct Call3 { address target; bool allowFailure; bytes callData; }
    struct Ret { bool success; bytes returnData; }
    function aggregate3(Call3[] calls) external payable returns (Ret[] memory returnData);
}

/// Вопросы, заданные узлу: «контракт:данные вызова».
pub type Seen = Arc<Mutex<HashSet<String>>>;

/// Узел записи полного обхода: aggregate3 по записанным ответам; считает вызовы внутри пачек.
async fn serve(c: &mut TcpStream, book: &HashMap<String, Option<String>>, asked: &AtomicUsize, seen: &Seen) {
    let (mut got, mut buf) = (Vec::new(), vec![0u8; 64 * 1024]);
    let ask: Value = loop {
        let Ok(k @ 1..) = c.read(&mut buf).await else { return };
        got.extend_from_slice(&buf[..k]);
        let text = String::from_utf8_lossy(&got);
        if let Some(v) = text.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str(b).ok()) {
            break v;
        }
    };
    if ask["method"] == "eth_blockNumber" {
        return reply(c, &ask, json!("0x7")).await;
    }
    if ask["method"] == "eth_chainId" {
        return reply(c, &ask, json!("0x1")).await; // Спрашивают только у Ethereum (chain_seen.rs verify_http).
    }
    let input: Bytes = ask["params"][0]["input"].as_str().unwrap().parse().unwrap();
    let calls = aggregate3Call::abi_decode(&input).unwrap().calls;
    asked.fetch_add(calls.len(), Ordering::SeqCst);
    let ret = |x: &Call3| {
        let key = format!("{:#x}:{}", x.target, x.callData);
        let a = book.get(&key).unwrap_or_else(|| panic!("нет в записи: {key}"));
        seen.lock().unwrap().insert(key);
        Ret { success: a.is_some(), returnData: a.as_deref().unwrap_or("0x").parse().unwrap() }
    };
    let out = Bytes::from(aggregate3Call::abi_encode_returns(&calls.iter().map(ret).collect::<Vec<_>>()));
    reply(c, &ask, json!(out)).await;
}

/// Ответ узла. Ошибок нет.
async fn reply(c: &mut TcpStream, ask: &Value, result: Value) {
    let body = json!({"jsonrpc": "2.0", "id": ask["id"], "result": result}).to_string();
    let head = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
    let _ = c.write_all((head + &body).as_bytes()).await;
}

pub async fn set(p: &Parts, name: &str, at: Scope, v: Value) {
    p.ctx.settings.set(name, at, Some(v), "тест").await.unwrap();
}

/// Якорь записи — USDC сети Arbitrum (developers.circle.com/stablecoins/usdc-contract-addresses).
pub const USDC: &str = "0xaf88d065e77c8cC2239327C5EDb3A432268e5831";
/// Обёртка натива записи — WETH сети Arbitrum.
pub const WETH: &str = "0x82aF49447D8a07e3bd95BD0d56f35241523fBab1";
pub const LIMIT: Duration = Duration::from_secs(60);

/// Настройки прохода: пачка 10 номеров — отступ перезапуска (18 пачек) меньше пути до обрыва. Ошибок нет.
pub fn cfg() -> Cfg {
    Cfg { mc: MC.parse().unwrap(), batch: 10 }
}

/// Обход в задаче; канал — на один кусок. Возвращает: задачу и канал. Ошибок нет.
pub fn walk(p: &Parts) -> (tokio::task::JoinHandle<()>, mpsc::Receiver<Vec<UniPool>>) {
    let (tx, rx) = mpsc::channel(1);
    let (ctx, u) = (p.ctx.clone(), p.universe());
    let t = tokio::spawn(async move {
        let mut fails = Fails::default();
        universe_import::run(&ctx, &u, &cfg(), 7, (&tx, &Notify::new()), &mut fails).await;
        assert!(fails.0.is_none(), "{:?}", fails.0);
    });
    (t, rx)
}

/// Следующий кусок. Паника — канал закрыт или срок.
pub async fn chunk(rx: &mut mpsc::Receiver<Vec<UniPool>>) -> Vec<UniPool> {
    timeout(LIMIT, rx.recv()).await.expect("срок").expect("канал закрыт")
}

/// Узел, отвечающий по книге «контракт:данные вызова» → ответ (None — откат). Возвращает: адрес, счётчик вызовов, вопросы.
pub async fn node(book: HashMap<String, Option<String>>) -> (String, Arc<AtomicUsize>, Seen) {
    let book = Arc::new(book);
    let (asked, seen) = (Arc::new(AtomicUsize::new(0)), Seen::default());
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let (n, s) = (asked.clone(), seen.clone());
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            let (b, n, s) = (book.clone(), n.clone(), s.clone());
            tokio::spawn(async move { serve(&mut c, &b, &n, &s).await });
        }
    });
    (url, asked, seen)
}

/// Площадка с одной DEX camelot-v4 на узле записи. Принимает: окружение. Возвращает: площадку, запись, счётчик вызовов,
/// заданные вопросы.
pub async fn stand(ctx: arb::venues::bsc_dex::ctx::Ctx) -> (Parts, Value, Arc<AtomicUsize>, Seen) {
    let open = |name: &str| -> Value {
        let gz = std::fs::File::open(format!("{DIR}/{name}.json.gz")).unwrap();
        serde_json::from_reader(flate2::read::GzDecoder::new(gz)).unwrap()
    };
    let (r, balances) = (open("arbitrum_camelot_v4_full"), open("arbitrum_camelot_v4_balances"));
    let mut book: HashMap<String, Option<String>> = serde_json::from_value(r["answers"].clone()).unwrap();
    book.extend(serde_json::from_value::<HashMap<String, Option<String>>>(balances["answers"].clone()).unwrap());
    let (url, asked, seen) = node(book).await;
    let p = Parts::new(ctx);
    for (name, v) in [("http.timeout_ms", 5000), ("http.body_idle_ms", 5000), ("http.total_ms", 10_000), ("http.max_body_bytes", 9_000_000)] {
        set(&p, name, Scope::Global, json!(v)).await;
    }
    let venue = || Scope::Venue("bsc_dex".into());
    for (name, v) in [("bsc.node_http_url", json!(url)), ("bsc.node_http_rps", json!(100_000)), ("dex.multicall3", json!(MC))] {
        set(&p, name, venue(), v).await;
    }
    let dex = || Scope::Dex("camelot-v4".into());
    set(&p, "dex.kind", dex(), json!("algebra_integral")).await;
    set(&p, "dex.factory", dex(), r["factory"].clone()).await;
    set(&p, "dex.position_manager", dex(), r["manager"].clone()).await;
    (p, r, asked, seen)
}
