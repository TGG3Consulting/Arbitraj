//! Файл: tests/universe_npm_common/mod.rs
//! Что делает: узел записи полного обхода менеджера Camelot V4 (Arbitrum, 2820 номеров, 40 пулов —
//! tests/data/universe_npm_2026-12-24/arbitrum_camelot_v4_full.json.gz) и площадка с одной этой DEX: aggregate3 отвечает
//! только записанным (нет в записи — паника), считает вызовы внутри пачек и помнит их (Seen). Остатки пулов — запись
//! arbitrum_camelot_v4_balances.json.gz того же дня.
//! Кто вызывает: tests/universe_npm_616.rs, tests/universe_old_616.rs.
//! От чего зависит: tests/route_common (ctx — подключает вызывающий), arb::venues::bsc_dex::parts.
#![allow(dead_code)]

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};

use alloy::sol_types::SolCall;
use alloy_primitives::Bytes;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;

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
