//! Файл: tests/kyber_transfer_unknown_611.rs
//! Что проверяет: решение 611 — перевод монеты из кошелька через KyberSwap (venues/kyberswap/transfer.rs withdraw), который
//! узел мог принять, — «исход неизвестен», а не код, по которому правило шлюза может повторить вывод. Настоящий транспорт
//! адаптера и локальный узел JSON-RPC; ответы — по протоколу, числа и ключ — параметр теста (записи узла нет):
//! - узел принял транзакцию, квитанции к сроку нет — OutcomeUnknown с фактом транзакции (отмен у KyberSwap нет);
//! - на eth_sendRawTransaction ответ оборван или HTTP 502 — то же;
//! - узел явно отказал («insufficient funds») — прежний код: перевод не ушёл.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::kyberswap (ctx, state, transfer), arb::core::op_error, arb::settings, arb::storage, arb::secrets.

use alloy_primitives::{Address, address};
use arb::core::op_error::OpError;
use arb::core::types::{Asset, VenueId, WithdrawRequest};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::secrets::crypto::KdfParams;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::kyberswap::{ctx::Ctx, state::Parts, transfer};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use zeroize::Zeroizing;

const USDT: Address = address!("0x55d398326f99059fF775485246999027B3197955");
const SECRET: &str = "bsc_dex.wallet_key";
const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};

/// Что узел делает с eth_sendRawTransaction.
#[derive(Clone, Copy, Debug)]
enum Node {
    Accepts,
    Drops,
    Http502,
    Refuses,
}

/// Ответ узла: (статус, тело); None — соединение обрывается без ответа.
fn answer(req: &str, mode: Node) -> Option<(u16, String)> {
    let ok = |v: Value| Some((200, json!({ "jsonrpc": "2.0", "id": 1, "result": v }).to_string()));
    if req.contains("eth_sendRawTransaction") {
        return match mode {
            Node::Accepts => ok(json!(format!("0x{}", "11".repeat(32)))),
            Node::Drops => None,
            Node::Http502 => Some((502, "bad gateway".into())),
            Node::Refuses => {
                let e = json!({ "code": -32000, "message": "insufficient funds for gas * price + value" });
                Some((200, json!({ "jsonrpc": "2.0", "id": 1, "error": e }).to_string()))
            }
        };
    }
    if req.contains("eth_getTransactionReceipt") {
        return ok(Value::Null);
    }
    ok(json!("0x5208"))
}

async fn node(mode: Node) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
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
                let Some((code, body)) = answer(&String::from_utf8_lossy(&buf[..n]), mode) else {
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
    url
}

async fn parts(mode: Node) -> Parts {
    let d = std::env::temp_dir().join(format!("arb-kyber-611-{mode:?}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let g = |k: &'static str, v: Value| (k, Scope::Global, v);
    for (k, sc, v) in [
        g("kyber.node_http_url", json!(node(mode).await)),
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
    p
}

async fn withdraw(mode: Node) -> GatewayError {
    let req = WithdrawRequest {
        venue: VenueId("kyberswap".into()),
        asset: Asset { chain: None, ticker: "USDT".into(), contract: Some(USDT) },
        network: "BSC".into(),
        address: "0x7f179f0808d7c43f750d154e026c07c069ae97ba".into(),
        amount: Decimal::new(5884, 2),
        deal_id: "k1".into(),
    };
    match transfer::withdraw(&parts(mode).await, req).await {
        Ok(t) => panic!("{mode:?}: ждали ошибку, а {t:?}"),
        Err(e) => e,
    }
}

#[tokio::test]
async fn transfer_that_may_have_left_is_never_repeated() {
    for mode in [Node::Accepts, Node::Drops, Node::Http502] {
        let e = withdraw(mode).await;
        assert_eq!(e.code, ErrorCode::OutcomeUnknown, "{mode:?}: {}", e.message);
        assert!(e.tx.is_some(), "{mode:?}: факт транзакции в ошибке");
        assert!(!arb::gateway::rules::retry_allowed(e.code) && !OpError::from(&e).withdraw_unsent(), "{mode:?}");
    }
    let e = withdraw(Node::Refuses).await;
    assert_eq!(e.code, ErrorCode::InsufficientBalance, "{}", e.message);
    assert!(OpError::from(&e).withdraw_unsent());
}
