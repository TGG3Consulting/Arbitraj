//! Файл: tests/multicur_dex_out_770.rs
//! Что проверяет: решение 770, П4.3 — котировка обмена валюты возврата не ждёт узел: разрешение кошелька, которого нет в памяти, — «газ approve нужен», а
//! читает его фон в общую память; дальше расчёты берут его оттуда, после транзакции кошелька оно дочитывается само (wallet/allow_cache.rs quiet).
//! Узел — локальный: отвечает на allowance числом теста и помнит запросы.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::bsc_dex, tests/route_common.

mod route_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use alloy_primitives::{Address, U256};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::wallet::allow_cache::Allowances;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::Semaphore;

/// Узел: сколько спросили, что отвечает, молчит ли (0 разрешений), сбоит ли.
struct Node {
    asked: AtomicUsize,
    value: AtomicUsize,
    gate: Semaphore,
    broken: AtomicBool,
}

impl Node {
    fn asked(&self) -> usize {
        self.asked.load(Ordering::SeqCst)
    }
}

async fn node(value: usize) -> (Arc<Node>, Ctx) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let n = Arc::new(Node { asked: AtomicUsize::new(0), value: AtomicUsize::new(value), gate: Semaphore::new(0), broken: AtomicBool::new(false) });
    let me = n.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let me = me.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 64 * 1024];
                let k = s.read(&mut buf).await.unwrap_or(0);
                let text = String::from_utf8_lossy(&buf[..k]).to_string();
                let v: Value = serde_json::from_str(text.split("\r\n\r\n").nth(1).unwrap_or("")).unwrap_or(Value::Null);
                me.asked.fetch_add(1, Ordering::SeqCst);
                let _pass = me.gate.acquire().await.unwrap();
                // Одно число на все слова ответа: сумма и срок Permit2 — тоже оно.
                let word = format!("{:064x}", me.value.load(Ordering::SeqCst));
                let body = if me.broken.load(Ordering::SeqCst) {
                    json!({"jsonrpc": "2.0", "id": v["id"], "error": {"code": -32000, "message": "составлено: сбой узла"}})
                } else {
                    json!({"jsonrpc": "2.0", "id": v["id"], "result": format!("0x{word}{word}{word}")})
                };
                let body = body.to_string();
                let head = "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\nconnection: close";
                let _ = s.write_all(format!("{head}\r\ncontent-length: {}\r\n\r\n{body}", body.len()).as_bytes()).await;
            });
        }
    });
    let ctx = route_common::ctx().await;
    for (k, v) in [
        ("bsc.node_http_url", json!(url)), ("bsc.node_http_rps", json!(1000)), ("http.timeout_ms", json!(60_000)),
        ("http.body_idle_ms", json!(60_000)), ("http.total_ms", json!(60_000)), ("http.max_body_bytes", json!(1_000_000)),
    ] {
        ctx.settings.set(k, Scope::Global, Some(v), "тест").await.unwrap();
    }
    (n, ctx)
}

const R: Address = Address::repeat_byte(1);
const WALLET: Address = Address::repeat_byte(2);
const PERMIT2: Address = Address::repeat_byte(3);
const ROUTER: Address = Address::repeat_byte(4);

/// Один расчёт: своя тихая копия памяти, разрешение исполнителю и пара Permit2. Дольше секунды — ждал узел.
async fn calc(shared: &Allowances, ctx: &Ctx) -> (U256, U256) {
    let work = async {
        let copy = shared.quiet(ctx);
        let own = copy.erc20(ctx, R, WALLET, ROUTER).await.unwrap();
        (own, copy.read(ctx, R, WALLET, PERMIT2, ROUTER).await.unwrap().permit2)
    };
    tokio::time::timeout(Duration::from_secs(1), work).await.expect("расчёт ждал узел")
}

async fn until(what: &str, ok: impl AsyncFn() -> bool) {
    for _ in 0..500 {
        if ok().await {
            return;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("не дождались: {what}");
}

#[tokio::test]
async fn swap_quote_never_waits_for_node() {
    let (node, ctx) = node(500).await;
    let shared = Allowances::default();
    let (none, some) = ((U256::ZERO, U256::ZERO), (U256::from(500), U256::from(500)));
    assert_eq!(calc(&shared, &ctx).await, none, "узел молчит — разрешения считаются отсутствующими");
    assert_eq!(calc(&shared, &ctx).await, none);
    node.gate.add_permits(1000);
    until("разрешения в общей памяти", async || calc(&shared, &ctx).await == some).await;
    // allowance исполнителю и пара Permit2 — три вопроса, сколько бы расчётов ни прошло.
    assert_eq!(node.asked(), 3);
    for _ in 0..2 {
        assert_eq!(calc(&shared, &ctx).await, some);
    }
    assert_eq!(node.asked(), 3, "два расчёта подряд — ноль чтений узла");
    // Транзакция кошелька: память дочитывается сама, до следующего расчёта.
    node.value.store(700, Ordering::SeqCst);
    shared.clear();
    until("перечитано", async || node.asked() == 6).await;
    let now = (U256::from(700), U256::from(700));
    until("новые разрешения", async || calc(&shared, &ctx).await == now).await;
    assert_eq!(node.asked(), 6);
}

/// Сбой узла не запоминается: следующий расчёт спросит снова. Обычный снимок (решение 217) узел ждёт, как раньше.
#[tokio::test]
async fn failed_read_is_asked_again_and_plain_copy_still_waits() {
    let (node, ctx) = node(500).await;
    node.gate.add_permits(1000);
    node.broken.store(true, Ordering::SeqCst);
    let shared = Allowances::default();
    calc(&shared, &ctx).await;
    until("узел ответил сбоем", async || node.asked() >= 2).await;
    node.broken.store(false, Ordering::SeqCst);
    until("спросили снова", async || calc(&shared, &ctx).await == (U256::from(500), U256::from(500))).await;
    let fresh = Allowances::default();
    let before = node.asked();
    assert_eq!(fresh.snapshot().erc20(&ctx, R, WALLET, ROUTER).await.unwrap(), U256::from(500));
    assert_eq!(node.asked(), before + 1);
}
