//! Файл: tests/kyber_611_common/mod.rs
//! Что делает: общее для тестов решения 611 по KyberSwap: локальный узел JSON-RPC (ответы — по протоколу, числа и ключ —
//! параметр теста, записи узла нет) и состояние адаптера на нём — настоящий транспорт, SQLite и хранилище секретов.
//! Кто вызывает: tests/kyber_transfer_unknown_611.rs, tests/kyber_swap_unknown_611.rs.
//! От чего зависит: arb::venues::kyberswap (ctx, state), arb::settings, arb::storage, arb::secrets.

#![allow(dead_code)]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use alloy_primitives::{Address, address};
use arb::secrets::crypto::KdfParams;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::kyberswap::{ctx::Ctx, state::Parts};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use zeroize::Zeroizing;

pub const USDT: Address = address!("0x55d398326f99059fF775485246999027B3197955");
const SECRET: &str = "bsc_dex.wallet_key";
const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};

/// Что узел делает с eth_sendRawTransaction.
#[derive(Clone, Copy, Debug)]
pub enum Node {
    Accepts,
    Drops,
    Http502,
    /// Явный отказ узла с этим текстом.
    Refuses(&'static str),
    /// Решение 613: «nonce too low», номер в сети уже занят; `mined` — квитанция по хешу есть.
    Taken { mined: bool },
    /// Решение 613: лимит запросов узла внутри JSON при HTTP 200 (EIP-1474).
    Limited,
}

/// Ответ узла (sent — сколько отправок уже было): (статус, тело); None — соединение обрывается без ответа.
fn answer(req: &str, mode: Node, sent: usize) -> Option<(u16, String)> {
    let ok = |v: Value| Some((200, json!({ "jsonrpc": "2.0", "id": 1, "result": v }).to_string()));
    let refuse = |code: i64, message: &str| {
        let e = json!({ "code": code, "message": message });
        Some((200, json!({ "jsonrpc": "2.0", "id": 1, "error": e }).to_string()))
    };
    if req.contains("eth_sendRawTransaction") {
        return match mode {
            Node::Accepts => ok(json!(format!("0x{}", "11".repeat(32)))),
            Node::Drops => None,
            Node::Http502 => Some((502, "bad gateway".into())),
            Node::Refuses(message) => refuse(-32000, message),
            Node::Taken { .. } => refuse(-32000, "nonce too low"),
            Node::Limited => refuse(-32005, "limit exceeded"),
        };
    }
    if req.contains("eth_getTransactionReceipt") {
        let r = json!({ "status": "0x1", "blockNumber": "0x10", "gasUsed": "0x5208", "effectiveGasPrice": "0x1", "logs": [] });
        return ok(if matches!(mode, Node::Taken { mined: true }) { r } else { Value::Null });
    }
    // Номер до отправки — 0x5208; после отказа «nonce too low» в сети уже следующий.
    if req.contains("eth_getTransactionCount") && sent > 0 && matches!(mode, Node::Taken { .. }) {
        return ok(json!("0x5209"));
    }
    // Чтение контракта (allowance) — разрешения хватает.
    if req.contains("eth_call") {
        return ok(json!(format!("0x{}", "ff".repeat(32))));
    }
    ok(json!("0x5208"))
}

/// Узел. Возвращает: адрес, сколько раз просили отправить транзакцию.
async fn node(mode: Node) -> (String, Arc<AtomicUsize>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let sent = Arc::new(AtomicUsize::new(0));
    let count = sent.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let count = count.clone();
            tokio::spawn(async move {
                let mut buf = vec![0u8; 64 * 1024];
                let mut n = 0;
                // Заголовки и тело могут прийти разными кусками: читаем до конца JSON.
                while !buf[..n].ends_with(b"}") {
                    match s.read(&mut buf[n..]).await {
                        Ok(k) if k > 0 => n += k,
                        _ => return,
                    }
                }
                let req = String::from_utf8_lossy(&buf[..n]);
                if req.contains("eth_sendRawTransaction") {
                    count.fetch_add(1, Ordering::SeqCst);
                }
                let Some((code, body)) = answer(&req, mode, count.load(Ordering::SeqCst)) else {
                    return;
                };
                let r = format!(
                    "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(r.as_bytes()).await;
            });
        }
    });
    (url, sent)
}

/// Состояние KyberSwap на узле. Возвращает: состояние, счётчик отправок.
pub async fn parts(mode: Node) -> (Parts, Arc<AtomicUsize>) {
    static DIRS: AtomicUsize = AtomicUsize::new(0);
    let n = DIRS.fetch_add(1, Ordering::SeqCst);
    let d = std::env::temp_dir().join(format!("arb-kyber-611-{n}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let (url, sent) = node(mode).await;
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let g = |k: &'static str, v: Value| (k, Scope::Global, v);
    for (k, sc, v) in [
        g("kyber.node_http_url", json!(url)),
        g("kyber.receipt_poll_ms", json!(20)),
        g("kyber.receipt_timeout_ms", json!(200)),
        g("kyber.gas_price_markup_pct", json!("0")),
        g("kyber.gas_limit_margin_pct", json!("0")),
        g("kyber.http_timeout_ms", json!(5000)),
        g("http.body_idle_ms", json!(5000)),
        g("http.total_ms", json!(10000)),
        g("http.max_body_bytes", json!(1_000_000)),
        ("venue.bsc_network", Scope::Venue("kyberswap".into()), json!("BSC")),
    ] {
        settings.set(k, sc, Some(v), "тест").await.unwrap();
    }
    let vault = arb::secrets::Vault::locked(d.join("secrets.enc"));
    let pw = || Zeroizing::new("pw".to_string());
    vault.create(pw(), KDF).await.unwrap();
    let key = Zeroizing::new("01".repeat(32));
    vault.change(pw(), SECRET, Some(key), KDF).await.unwrap();
    let ctx = Ctx {
        settings: settings.clone(),
        vault,
        http: reqwest::Client::new(),
        journal,
        raw: RawLog::start(d.join("raw"), settings),
        pace: Default::default(),
        wallet: Some(SECRET.into()),
    };
    let p = Parts::new(ctx);
    p.remember_decimals(USDT, 18);
    (p, sent)
}
