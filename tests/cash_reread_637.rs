//! Файл: tests/cash_reread_637.rs
//! Что делает: решение 637 — касса DEX ↔ DEX (place_cash.rs run, place_cash_seen.rs) не теряет перевод, если перечтение
//! не удалось. Одна площадка и один кошелёк, по порядку:
//! - монета прочитана нулём, пришёл Transfer, пачка упала — на следующей голове читается снова, остаток виден; дальше без
//!   перевода не читается. До 637 перевод терялся вместе с пачкой: второго запроса не было, и этот шаг падал;
//! - шаг вышел до запроса (dex.multicall3 не задана) — перевод ждёт настройки (до 637 терялся);
//! - Transfer, пришедший, пока узел отвечает на прошлый, — ещё одно чтение;
//! - dex_dex.enabled = нет — запросов нет, перевод ждёт включения.
//!
//! Остатки — записанные ответы balanceOf USDT BSC (tests/data/executor_v5_bsc_live_2026-11-23), узел-петля отдаёт их
//! ответом aggregate3; сбой — ошибка JSON-RPC. Ключ — тестовый вектор Hardhat Network, счёт #0.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (ctx), arb::venues::bsc_dex::{parts, place_cash, resubscribe, node}, axum.

mod route_common;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256, address, hex};
use axum::{Json, Router, routing::post};
use serde_json::{Value, json};
use tokio::sync::Notify;
use zeroize::Zeroizing;

use arb::core::types::Asset;
use arb::secrets::crypto::KdfParams;
use arb::settings::accounts::ROW_DEX_DEX;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::{node::multicall::IMulticall3, parts::Parts, place_cash, resubscribe::Subs};

const KEY: &str = "ac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
const OWNER: Address = address!("0xf39Fd6e51aad88F6F4ce6aB8827279cffFb92266");
const USDT: Address = address!("0x55d398326f99059ff775485246999027b3197955");
/// Время, за которое лишний запрос дошёл бы до узла.
const QUIET: Duration = Duration::from_millis(300);
const MC: &str = "0xca11bde05977b3631167028862be2a173976ca11";

/// Узел: что отвечает balanceOf сейчас, сколько раз спросили, «упасть один раз», «держать ответ».
#[derive(Clone, Default)]
struct Node {
    units: Arc<Mutex<Bytes>>,
    asked: Arc<AtomicUsize>,
    fail: Arc<AtomicBool>,
    hold: Arc<AtomicBool>,
    go: Arc<Notify>,
}

impl Node {
    fn set(&self, units: &Bytes) {
        *self.units.lock().unwrap() = units.clone();
    }
    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }

    /// Ответ пачки: остаток — на миг запроса.
    async fn answer(self, b: Value) -> Json<Value> {
        assert_eq!(b["method"], "eth_call", "{b}");
        let input = hex::decode(b["params"][0]["input"].as_str().unwrap()).unwrap();
        let n = IMulticall3::aggregate3Call::abi_decode(&input).unwrap().calls.len();
        let units = self.units.lock().unwrap().clone();
        self.asked.fetch_add(1, Ordering::SeqCst);
        if self.hold.swap(false, Ordering::SeqCst) {
            self.go.notified().await;
        }
        if self.fail.swap(false, Ordering::SeqCst) {
            return Json(json!({"jsonrpc": "2.0", "id": b["id"], "error": {"code": -32000, "message": "header not found"}}));
        }
        let one = IMulticall3::Result { success: true, returnData: units };
        let out = IMulticall3::aggregate3Call::abi_encode_returns(&vec![one; n]);
        Json(json!({"jsonrpc": "2.0", "id": b["id"], "result": hex::encode_prefixed(out)}))
    }
}

/// Записанные ответы balanceOf USDT: (ноль, 1000 USDT).
fn recorded() -> (Bytes, Bytes) {
    let raw = include_str!("data/executor_v5_bsc_live_2026-11-23/raw_rpc.json");
    let rec: Vec<Value> = serde_json::from_str(raw).unwrap();
    let find = |want: U256| -> Bytes {
        let text = |v: &Value| v.as_str().unwrap_or_default().to_lowercase();
        let ours = |p: &Value| text(&p["to"]) == format!("{USDT:#x}") && text(&p["input"]).starts_with("0x70a08231");
        let all = rec.iter().filter(|e| e["method"] == "eth_call" && ours(&e["params"][0]));
        let mut got = all.filter_map(|e| hex::decode(e["result"].as_str()?).ok());
        got.find(|r| r.len() == 32 && U256::from_be_slice(r) == want).expect("остаток в записи").into()
    };
    (find(U256::ZERO), find(U256::from(1000) * U256::from(10).pow(U256::from(18))))
}

async fn set(p: &Parts, name: &str, v: Option<Value>) {
    p.ctx.settings.set(name, Scope::Venue("bsc_dex".into()), v, "тест").await.unwrap_or_else(|e| panic!("{name}: {e}"));
}

/// Площадка bsc_dex с кошельком строки «DEX ↔ DEX» и узлом `node`. Ошибок нет (паника теста).
async fn place(node: &Node) -> Parts {
    let p = Parts::new(route_common::ctx().await);
    let n = node.clone();
    let reply = move |Json(b): Json<Value>| n.clone().answer(b);
    let socket = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", socket.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(socket, Router::new().route("/", post(reply))).await.unwrap() });
    for name in ["http.timeout_ms", "http.body_idle_ms", "http.total_ms", "http.max_body_bytes"] {
        p.ctx.settings.set(name, Scope::Global, Some(json!(60_000)), "тест").await.unwrap();
    }
    for (name, v) in [
        ("bsc.node_http_url", json!(url)),
        ("dex.multicall3", json!(MC)),
        ("dex_dex.enabled", json!(true)),
        ("dex_dex.universe_batch", json!(100)),
        ("dex_dex.universe_rps", json!(1000)),
    ] {
        set(&p, name, Some(v)).await;
    }
    let (kdf, pw) = (KdfParams { memory_kib: 64, iterations: 1, parallelism: 1 }, Zeroizing::new("pw".to_string()));
    p.ctx.vault.create(pw.clone(), kdf).await.unwrap();
    p.ctx.vault.change(pw, "wallet.test.key", Some(Zeroizing::new(KEY.into())), kdf).await.unwrap();
    let a = p.ctx.settings.accounts();
    a.add("w1", "касса", "wallet.test.key", "bsc_dex", "тест").await.unwrap();
    a.map_set(ROW_DEX_DEX, Some("w1"), "тест").await.unwrap();
    let usdt = Asset { chain: None, ticker: "USDT".into(), contract: Some(USDT) };
    p.universe().tokens.sync(None, &[usdt]);
    p
}

/// Ждёт, пока `ok` не станет верным (до 5 с). Ошибок нет (паника теста).
async fn until(what: &str, ok: impl Fn() -> bool) {
    let wait = async {
        while !ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(5), wait).await.unwrap_or_else(|_| panic!("не дождались: {what}"));
}

#[tokio::test]
async fn transfer_waits_until_it_is_read() {
    let (zero, full) = recorded();
    let node = Node::default();
    node.set(&zero);
    let p = place(&node).await;
    let cash = p.universe().cash;
    let have = HashMap::from([(USDT, U256::from_be_slice(&full))]);
    let transfer = || place_cash::seen("bsc_dex", OWNER, USDT);
    tokio::spawn(place_cash::run(p.clone(), p.universe(), Subs::default()));
    tokio::time::sleep(Duration::from_millis(50)).await; // задача подписалась на голову

    p.heads.observe(1);
    until("первое чтение", || cash.due(&[OWNER], &[USDT], &Default::default()).is_empty()).await;
    assert!(cash.held().is_empty() && node.asked() == 1);
    // Пачка упала — перевод ждёт следующей головы.
    transfer();
    node.set(&full);
    node.fail.store(true, Ordering::SeqCst);
    p.heads.observe(2);
    until("пачка упала", || node.asked() == 2).await;
    tokio::time::sleep(QUIET).await;
    assert!(cash.held().is_empty());
    p.heads.observe(3);
    until("остаток виден после повтора", || cash.held() == have).await;
    p.heads.observe(4);
    tokio::time::sleep(QUIET).await;
    assert_eq!(node.asked(), 3, "прочитанная пара без перевода читается снова");
    // Шаг вышел до запроса.
    node.set(&zero);
    set(&p, "dex.multicall3", None).await;
    transfer();
    p.heads.observe(5);
    tokio::time::sleep(QUIET).await;
    assert_eq!(node.asked(), 3);
    set(&p, "dex.multicall3", Some(json!(MC))).await;
    p.heads.observe(6);
    until("перевод дождался настройки", || cash.held().is_empty()).await;
    assert_eq!(node.asked(), 4);
    // Перевод пришёл, пока узел отвечает на прошлый: ответ с нулём, потом чтение ещё раз.
    transfer();
    node.hold.store(true, Ordering::SeqCst);
    p.heads.observe(7);
    until("запрос на узле", || node.asked() == 5).await;
    node.set(&full);
    transfer();
    node.go.notify_one();
    tokio::time::sleep(QUIET).await;
    assert!(cash.held().is_empty(), "ответ — на миг запроса");
    p.heads.observe(8);
    until("второй перевод прочитан", || cash.held() == have).await;
    assert_eq!(node.asked(), 6);
    // Выключено — запросов нет, перевод ждёт.
    set(&p, "dex_dex.enabled", Some(json!(false))).await;
    transfer();
    node.set(&zero);
    p.heads.observe(9);
    tokio::time::sleep(QUIET).await;
    assert_eq!(node.asked(), 6);
    set(&p, "dex_dex.enabled", Some(json!(true))).await;
    p.heads.observe(10);
    until("перевод прочитан после включения", || cash.held().is_empty()).await;
}
