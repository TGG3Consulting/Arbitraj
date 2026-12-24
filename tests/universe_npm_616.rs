//! Файл: tests/universe_npm_616.rs
//! Что делает: решение 616, п. 7 — старые пулы по менеджерам позиций на записях узлов (tests/data/universe_npm_2026-12-24):
//! - формы (universe_npm.rs): позиция → ключ пула → вопрос → пул; вопросы и число пулов — как у сборщика записи;
//! - полный обход менеджера Camelot V4 (Arbitrum, 2820 номеров, 40 пулов) через локальный узел с записанными ответами:
//!   пулы без повторов, место обхода в базе, второй проход новых номеров не читает заново;
//! - вид без dex.position_manager, менеджер чужой фабрики — пропуск с причиной; Ethereum — без обхода.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (ctx), arb::venues::bsc_dex::pools::{universe_import, universe_npm, universe_store}.

mod route_common;

use std::collections::{HashMap, HashSet};
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, mpsc};

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::universe_npm::{self as npm, Form, Key};
use arb::venues::bsc_dex::pools::universe_store::{self as store, SRC_IMPORT, UniPool};
use arb::venues::bsc_dex::pools::{universe_import, universe_wave2::Fails, universe_waves::Cfg};

const DIR: &str = "tests/data/universe_npm_2026-12-24";
const MC: &str = "0xcA11bde05977b3631167028862bE2a173976CA11";

alloy::sol! {
    struct Call3 { address target; bool allowFailure; bytes callData; }
    struct Ret { bool success; bytes returnData; }
    function aggregate3(Call3[] calls) external payable returns (Ret[] memory returnData);
}

/// Записанные ответы: null — откат. Ошибок нет (паника теста).
fn answers(v: &Value) -> Vec<Result<Bytes, String>> {
    let one = |x: &Value| x.as_str().map(|s| s.parse().unwrap()).ok_or_else(|| "откат".to_string());
    v.as_array().unwrap().iter().map(one).collect()
}

/// Ключи без повторов в порядке позиций. Ошибок нет.
fn unique(keys: impl Iterator<Item = Key>) -> Vec<Key> {
    let mut seen = HashSet::new();
    keys.filter(|k| seen.insert(*k)).collect()
}

#[test]
fn every_form_finds_recorded_pools() {
    for (name, want) in [("bsc_pancake_v3", 3), ("base_uniswap_v3", 10), ("arbitrum_camelot_v4", 6), ("base_quickswap_v4", 1), ("base_uniswap_v4", 51), ("bsc_infinity_cl", 4)] {
        let r: Value = serde_json::from_str(&std::fs::read_to_string(format!("{DIR}/{name}.json")).unwrap()).unwrap();
        let form = match r["form"].as_str().unwrap() {
            "v3" => Form::V3,
            "algebra" => Form::Algebra,
            "v4" => Form::V4,
            _ => Form::InfCl,
        };
        let adr = |k: &str| Address::from_str(r[k].as_str().unwrap()).unwrap();
        let (manager, owner) = (adr("manager"), adr("owner"));
        let (keys, asked, got) = if form.by_id() {
            assert_eq!(answers(&r["liquidity"]).iter().filter(|a| npm::alive(a)).count(), r["info"].as_array().unwrap().len(), "{name}");
            (unique(answers(&r["info"]).iter().filter_map(npm::info_key)), &r["key_calls"], &r["keys"])
        } else {
            (unique(answers(&r["positions"]).iter().filter_map(|a| form.position(a))), &r["pool_calls"], &r["pools"])
        };
        assert_eq!(keys.len(), want, "{name}");
        for ((k, call), a) in keys.iter().zip(asked.as_array().unwrap()).zip(answers(got)) {
            assert_eq!(npm::ask(k, owner, manager).1.to_string(), call.as_str().unwrap(), "{name}");
            let (at, id, x, y) = npm::pool(form, k, owner, &a).unwrap_or_else(|| panic!("{name}: {k:?}: {a:?}"));
            assert!(!at.is_zero() && x < y && id.is_some() == form.by_id(), "{name}");
        }
        // Ключ другого пула того же менеджера с этим PoolId не сходится.
        if form.by_id() {
            assert!(npm::pool(form, &keys[0], owner, &answers(got)[1]).is_none(), "{name}");
        }
    }
}

/// Узел записи полного обхода: aggregate3 по записанным ответам; считает вызовы внутри пачек.
async fn serve(c: &mut TcpStream, book: &HashMap<String, Option<String>>, asked: &AtomicUsize) {
    let (mut got, mut buf) = (Vec::new(), vec![0u8; 64 * 1024]);
    let ask: Value = loop {
        let Ok(k @ 1..) = c.read(&mut buf).await else { return };
        got.extend_from_slice(&buf[..k]);
        let text = String::from_utf8_lossy(&got);
        if let Some(v) = text.split_once("\r\n\r\n").and_then(|(_, b)| serde_json::from_str(b).ok()) {
            break v;
        }
    };
    let input: Bytes = ask["params"][0]["input"].as_str().unwrap().parse().unwrap();
    let calls = aggregate3Call::abi_decode(&input).unwrap().calls;
    asked.fetch_add(calls.len(), Ordering::SeqCst);
    let ret = |x: &Call3| {
        let a = book.get(&format!("{:#x}:{}", x.target, x.callData)).unwrap_or_else(|| panic!("нет в записи: {:#x} {}", x.target, x.callData));
        Ret { success: a.is_some(), returnData: a.as_deref().unwrap_or("0x").parse().unwrap() }
    };
    let out = Bytes::from(aggregate3Call::abi_encode_returns(&calls.iter().map(ret).collect::<Vec<_>>()));
    let body = json!({"jsonrpc": "2.0", "id": ask["id"], "result": out}).to_string();
    let head = format!("HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
    let _ = c.write_all((head + &body).as_bytes()).await;
}

async fn set(p: &Parts, name: &str, at: Scope, v: Value) {
    p.ctx.settings.set(name, at, Some(v), "тест").await.unwrap();
}

/// Один проход обхода: найденные пулы и число вызовов узла.
async fn pass(p: &Parts, asked: &AtomicUsize) -> Vec<UniPool> {
    let (tx, mut rx) = mpsc::channel(256);
    let (cfg, mut fails) = (Cfg { mc: MC.parse().unwrap(), batch: 100 }, Fails::default());
    asked.store(0, Ordering::SeqCst);
    universe_import::run(&p.ctx, &p.universe(), &cfg, 7, (&tx, &Notify::new()), &mut fails).await;
    assert!(fails.0.is_none(), "{:?}", fails.0);
    drop(tx);
    let mut out = Vec::new();
    while let Some(part) = rx.recv().await {
        out.extend(part);
    }
    out
}

#[tokio::test]
async fn full_scan_keeps_place_and_names_skipped_kinds() {
    let gz = std::fs::File::open(format!("{DIR}/arbitrum_camelot_v4_full.json.gz")).unwrap();
    let r: Value = serde_json::from_reader(flate2::read::GzDecoder::new(gz)).unwrap();
    let book: Arc<HashMap<String, Option<String>>> = Arc::new(serde_json::from_value(r["answers"].clone()).unwrap());
    let asked = Arc::new(AtomicUsize::new(0));
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let n = asked.clone();
    tokio::spawn(async move {
        while let Ok((mut c, _)) = l.accept().await {
            let (b, n) = (book.clone(), n.clone());
            tokio::spawn(async move { serve(&mut c, &b, &n).await });
        }
    });
    let p = Parts::new(route_common::ctx().await);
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

    let first = pass(&p, &asked).await;
    let last = r["last"].as_u64().unwrap();
    assert_eq!(first.len() as u64, r["pools"].as_u64().unwrap());
    assert_eq!(first.iter().map(|x| x.address).collect::<HashSet<_>>().len(), first.len(), "повторы");
    assert!(first.iter().all(|x| x.family == "camelot-v4" && x.source == SRC_IMPORT && x.block == 7 && x.id.is_none()));
    assert_eq!(asked.load(Ordering::SeqCst) as u64, last + first.len() as u64 + 3, "номер — один вызов, пул — один");
    assert_eq!(store::last(&p.ctx, "camelot-v4", SRC_IMPORT).await.unwrap(), Some(last + 1));
    let note = p.universe().status().import.unwrap();
    assert!(note.contains("менеджерам позиций: camelot-v4") && note.contains("pancakeswap_v3: dex.position_manager не задан"), "{note}");

    // Второй проход: отступ на пачки, которые могли не дойти до предотбора, и ничего больше.
    pass(&p, &asked).await;
    assert!(asked.load(Ordering::SeqCst) as u64 <= 1800 + first.len() as u64 + 3, "{asked:?}");

    // Менеджер чужой фабрики — вид пропущен с причиной; Ethereum — без обхода, узел не спрашивается.
    set(&p, "dex.factory", dex(), json!(MC)).await;
    assert!(pass(&p, &asked).await.is_empty());
    assert!(p.universe().status().import.unwrap().contains("а не с dex.factory"));
    set(&p, "dex.evm_chain_id", venue(), json!(1)).await;
    for _ in 0..100 {
        if p.ctx.chain_id() == Some(1) {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    assert!(pass(&p, &asked).await.is_empty());
    assert_eq!(asked.load(Ordering::SeqCst), 0);
}
