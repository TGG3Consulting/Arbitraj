//! Файл: tests/phemex_withdraw_611.rs
//! Что проверяет: решение 611 — Phemex принял вывод (в ответе есть id), а комиссия feeRv не разбирается: адаптер отдаёт
//! Transfer, а не ошибку, по которой правило шлюза могло бы повторить вывод. Настоящий транспорт адаптера и локальный
//! сервер. Записанного ответа на вывод в репозитории нет: вид ответа — из документации (#create-withdraw-request: data
//! {id, amountRv, feeRv, status}), числа — параметр теста.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::phemex (ctx, transfers), arb::settings, arb::storage, arb::secrets.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use arb::core::types::{Asset, TransferStatus, VenueId, WithdrawRequest};
use arb::secrets::crypto::KdfParams;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::phemex::{ctx::Ctx, symbols::Symbols, transfers};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use zeroize::Zeroizing;

const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};

/// Локальный сервер: один и тот же ответ на каждый запрос. Возвращает: адрес, счётчик запросов.
async fn serve(body: String) -> (String, Arc<AtomicU64>) {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let hits = Arc::new(AtomicU64::new(0));
    let n = hits.clone();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            let mut buf = vec![0u8; 16 * 1024];
            let _ = s.read(&mut buf).await;
            n.fetch_add(1, Ordering::SeqCst);
            let r = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = s.write_all(r.as_bytes()).await;
        }
    });
    (addr, hits)
}

async fn start(name: &str, fee: Value) -> (Ctx, Arc<AtomicU64>, Journal) {
    let d = std::env::temp_dir().join(format!("arb-phemex-wd-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let data = json!({ "id": 10000001, "amountRv": "57.84", "feeRv": fee, "status": "Pending Review" });
    let (url, hits) = serve(json!({ "code": 0, "msg": "OK", "data": data }).to_string()).await;
    let g = |k: &'static str, v: Value| (k, Scope::Global, v);
    let p = |k: &'static str, v: Value| (k, Scope::Venue("phemex".into()), v);
    for (k, sc, v) in [
        g("http.timeout_ms", json!(5000)),
        g("http.body_idle_ms", json!(5000)),
        g("http.total_ms", json!(10000)),
        g("http.max_body_bytes", json!(1_000_000)),
        p("venue.rest_url", json!(url)),
        p("venue.recv_window_ms", json!(5000)),
        p("venue.history_rows", json!(50)),
    ] {
        settings.set(k, sc, Some(v), "тест").await.unwrap();
    }
    let vault = arb::secrets::Vault::locked(d.join("secrets.enc"));
    let pw = || Zeroizing::new("pw".to_string());
    vault.create(pw(), KDF).await.unwrap();
    for (n, v) in [("phemex.api_key", "k"), ("phemex.api_secret", "s")] {
        let v = Zeroizing::new(v.to_string());
        vault.change(pw(), n, Some(v), KDF).await.unwrap();
    }
    let ctx = Ctx {
        settings: settings.clone(),
        vault,
        http: reqwest::Client::new(),
        journal: journal.clone(),
        raw: RawLog::start(d.join("raw"), settings),
    };
    (ctx, hits, journal)
}

fn request() -> WithdrawRequest {
    WithdrawRequest {
        venue: VenueId("phemex".into()),
        asset: Asset { chain: None, ticker: "USDT".into(), contract: None },
        network: "BEP20".into(),
        address: "0x7f179f0808d7c43f750d154e026c07c069ae97ba".into(),
        amount: Decimal::new(5884, 2),
        deal_id: "p1".into(),
    }
}

#[tokio::test]
async fn accepted_withdrawal_with_broken_fee_is_accepted() {
    for (name, fee, known) in [
        ("broken", json!("не число"), None),
        ("good", json!("1.00"), Some(Decimal::ONE)),
    ] {
        let (ctx, hits, journal) = start(name, fee).await;
        let t = transfers::withdraw(&ctx, &Symbols::default(), request()).await.unwrap();
        assert_eq!((t.venue_ref.as_str(), t.status), ("10000001", TransferStatus::Pending), "{name}");
        assert_eq!(t.fee.map(|c| c.amount), known, "{name}");
        assert_eq!(hits.load(Ordering::SeqCst), 1, "{name}: один запрос вывода");
        let warned = journal.list(100, None).await.unwrap();
        let warned = warned.iter().any(|e| e.message.contains("комиссия не разобрана"));
        assert_eq!(warned, known.is_none(), "{name}");
    }
}
