//! Файл: tests/phemex_deposit_562.rs
//! Что проверяет: решение 562 — депозиты Phemex на записанном ответе инцидента FLOKI 15.12.2026
//! (tests/data/phemex_deposit_2026-12-15/), через настоящий транспорт адаптера и локальный сервер:
//! (Т1, З, Р13) семь записей depositHist: по каждому хешу — сумма amountRv (1227.904 / 76.7407 ×4 / 76.7404 /
//!   32.8888), статус (Success — Credited; SecurityChecking — Sent, не отказ, #deposit-status), хеш записи; записи —
//!   новые первыми; чужой хеш — «пока не виден» (DepositNotCredited);
//! (Т5б, З) семь одновременных deposit_status по семи хешам — один запрос страницы; событие прихода монеты
//!   (Deposit, не своё) — ещё один; своё (own) — нет;
//! (Т5в, М) ответ дольше интервала: ждущие в очереди замка читают свежую страницу — один запрос на всех (задержку и
//!   интервал задаёт тест);
//! ответ 429 (записанный, code строкой "39995") — RateLimited.
//! Масштаб 1000FLOKI — записанный /public/products (products_1000FLOKI.json). Моков логики нет.
//! Один тест на файл: страницы и пауза — общие на процесс (один адаптер Phemex).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::phemex (ctx, deposits, deposit_page, reply, symbols, symbols_parse, errors),
//! arb::settings, arb::storage, arb::secrets, arb::gateway, arb::core::types.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arb::core::types::{Asset, BalanceChange, BalanceKind, TransferStatus, VenueId};
use arb::gateway::errors::ErrorCode;
use arb::secrets::crypto::KdfParams;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::journal::Journal;
use arb::storage::raw_log::RawLog;
use arb::venues::phemex::symbols::Symbols;
use arb::venues::phemex::symbols_parse::Parsed;
use arb::venues::phemex::{ctx::Ctx, deposit_page, deposits};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::broadcast;
use zeroize::Zeroizing;

const DIR: &str = "tests/data/phemex_deposit_2026-12-15";
const KDF: KdfParams = KdfParams {
    memory_kib: 64,
    iterations: 1,
    parallelism: 1,
};

/// Поле m строки сырого журнала (тело ответа как пришло).
fn body(file: &str) -> String {
    let raw = std::fs::read_to_string(format!("{DIR}/{file}")).unwrap();
    let v: Value = serde_json::from_str(&raw).unwrap();
    v["m"].as_str().unwrap().to_string()
}

/// Сервер: счётчик запросов depositHist, задержка ответа (мс), отдавать ли 429.
#[derive(Clone, Default)]
struct Srv {
    hits: Arc<AtomicU64>,
    delay: Arc<AtomicU64>,
    limited: Arc<Mutex<bool>>,
}

/// Локальный сервер Phemex с записанными телами. Возвращает: адрес.
async fn serve(srv: Srv) -> String {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = format!("http://{}", l.local_addr().unwrap());
    let (page, limited) = (body("depositHist_page.json"), body("depositHist_429.json"));
    tokio::spawn(async move {
        loop {
            let Ok((mut s, _)) = l.accept().await else {
                return;
            };
            let (srv, page, limited) = (srv.clone(), page.clone(), limited.clone());
            tokio::spawn(async move {
                let mut buf = vec![0u8; 16 * 1024];
                let _ = s.read(&mut buf).await;
                srv.hits.fetch_add(1, Ordering::SeqCst);
                let wait = srv.delay.load(Ordering::SeqCst);
                tokio::time::sleep(Duration::from_millis(wait)).await;
                let (code, body) = if *srv.limited.lock().unwrap() {
                    (429, limited)
                } else {
                    (200, page)
                };
                let r = format!(
                    "HTTP/1.1 {code} X\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = s.write_all(r.as_bytes()).await;
            });
        }
    });
    addr
}

/// Окружение адаптера Phemex (ключи в хранилище секретов, справочник — записанный масштаб 1000FLOKI).
async fn start(srv: Srv) -> (Ctx, Store, Symbols) {
    let d = std::env::temp_dir().join(format!("arb-phemex-dep-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let url = serve(srv).await;
    let g = |k: &str, v: Value| (k.to_string(), Scope::Global, v);
    let p = |k: &str, v: Value| (k.to_string(), Scope::Venue("phemex".into()), v);
    for (k, sc, v) in [
        g("http.timeout_ms", json!(5000)),
        g("http.body_idle_ms", json!(5000)),
        g("http.total_ms", json!(10000)),
        g("http.max_body_bytes", json!(1_000_000)),
        p("venue.rest_url", json!(url)),
        p("venue.recv_window_ms", json!(5000)),
        p("venue.history_rows", json!(50)),
        p("venue.symbols_refresh_s", json!(3600)),
        p("venue.status_poll_ms", json!(60_000)),
    ] {
        settings.set(&k, sc, Some(v), "тест").await.unwrap();
    }
    let vault = arb::secrets::Vault::locked(d.join("secrets.enc"));
    let pw = || Zeroizing::new("pw".to_string());
    vault.create(pw(), KDF).await.unwrap();
    for (n, v) in [("phemex.api_key", "k"), ("phemex.api_secret", "s")] {
        vault
            .change(pw(), n, Some(Zeroizing::new(v.to_string())), KDF)
            .await
            .unwrap();
    }
    let ctx = Ctx {
        settings: settings.clone(),
        vault,
        http: reqwest::Client::new(),
        journal,
        raw: RawLog::start(d.join("raw"), settings.clone()),
    };
    let products: Value = serde_json::from_str(
        &std::fs::read_to_string(format!("{DIR}/products_1000FLOKI.json")).unwrap(),
    )
    .unwrap();
    let c = &products["currencies"][0];
    let scales = HashMap::from([(
        c["currency"].as_str().unwrap().to_string(),
        c["valueScale"].as_u64().unwrap() as u32,
    )]);
    let symbols = Symbols::default();
    symbols.load(
        Parsed {
            pairs: HashMap::new(),
            scales,
            skipped: Vec::new(),
        },
        chrono::Utc::now(),
    );
    (ctx, settings, symbols)
}

/// Записи страницы: (хеш, сумма, статус) в порядке ответа.
fn records() -> Vec<(String, String, String)> {
    let page: Value = serde_json::from_str(&body("depositHist_page.json")).unwrap();
    page["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| {
            let f = |k: &str| r[k].as_str().unwrap().to_string();
            (f("txHash"), f("amountRv"), f("status"))
        })
        .collect()
}

fn coin() -> Asset {
    Asset {
        chain: None,
        ticker: "1000FLOKI".into(),
        contract: None,
    }
}

/// Событие прихода монеты из потока аккаунта.
fn event(own: bool) -> BalanceChange {
    BalanceChange {
        venue: VenueId("phemex".into()),
        asset: coin(),
        delta: Decimal::new(12_279_040, 4),
        kind: if own {
            BalanceKind::Other
        } else {
            BalanceKind::Deposit
        },
        own,
        tx_hash: None,
        at: chrono::Utc::now(),
        source: "тест".into(),
        account: None,
        log_index: None,
    }
}

#[tokio::test]
async fn recorded_deposit_page() {
    let srv = Srv::default();
    let (ctx, s, symbols) = start(srv.clone()).await;
    let recs = records();
    assert_eq!(recs.len(), 7);
    // Порядок записей — новые первыми (createdAt и id убывают).
    let page: Value = serde_json::from_str(&body("depositHist_page.json")).unwrap();
    let ids: Vec<i64> = page["data"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["id"].as_i64().unwrap())
        .collect();
    assert!(ids.windows(2).all(|w| w[0] > w[1]), "{ids:?}");

    // Т1 + Т5б: семь одновременных запросов — одна страница; суммы, статусы, хеши.
    let asset = coin();
    let all = futures_util::future::join_all(
        recs.iter()
            .map(|(tx, _, _)| deposits::deposit_status(&ctx, &symbols, &asset, tx)),
    )
    .await;
    assert_eq!(srv.hits.load(Ordering::SeqCst), 1, "один запрос на всех");
    let mut sum = Decimal::ZERO;
    for ((tx, amount, status), got) in recs.iter().zip(all) {
        let t = got.unwrap();
        assert_eq!(t.amount, amount.parse::<Decimal>().unwrap(), "{tx}");
        assert_eq!(t.tx_hash.as_deref(), Some(tx.as_str()));
        let want = if status == "Success" {
            TransferStatus::Credited
        } else {
            TransferStatus::Sent
        };
        assert_eq!(t.status, want, "{tx} {status}");
        sum += t.amount;
    }
    let got: Vec<String> = recs.iter().map(|r| r.1.clone()).collect();
    assert_eq!(
        got,
        [
            "32.8888", "76.7404", "76.7407", "76.7407", "76.7407", "76.7407", "1227.904"
        ]
    );
    assert_eq!(
        sum,
        "1644.496".parse::<Decimal>().unwrap(),
        "семь записей; восьмой (0x85b355a7…) в этом ответе нет"
    );
    // Чужой хеш — «пока не виден» (страница та же, запроса нет).
    let other = format!("{}00", &recs[0].0[..recs[0].0.len() - 2]);
    let e = deposits::deposit_status(&ctx, &symbols, &asset, &other)
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::DepositNotCredited, "{}", e.message);
    assert_eq!(srv.hits.load(Ordering::SeqCst), 1);

    // Событие прихода (Deposit, не своё) — страница устарела; своё — нет.
    deposit_page::on_balance(&event(true));
    deposits::deposit_status(&ctx, &symbols, &asset, &recs[0].0)
        .await
        .unwrap();
    assert_eq!(
        srv.hits.load(Ordering::SeqCst),
        1,
        "своё событие страницу не сбрасывает"
    );
    deposit_page::on_balance(&event(false));
    deposits::deposit_status(&ctx, &symbols, &asset, &recs[0].0)
        .await
        .unwrap();
    assert_eq!(srv.hits.load(Ordering::SeqCst), 2);

    // Т5в: ответ дольше интервала — очередь замка читает свежую страницу.
    s.set(
        "venue.status_poll_ms",
        Scope::Venue("phemex".into()),
        Some(json!(100)),
        "тест",
    )
    .await
    .unwrap();
    srv.delay.store(300, Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(150)).await;
    let all = futures_util::future::join_all(
        recs.iter()
            .map(|(tx, _, _)| deposits::deposit_status(&ctx, &symbols, &asset, tx)),
    )
    .await;
    assert!(all.iter().all(Result::is_ok));
    assert_eq!(
        srv.hits.load(Ordering::SeqCst),
        3,
        "один запрос при ответе дольше интервала"
    );

    // Записанный 429 (code строкой "39995") — RateLimited.
    srv.delay.store(0, Ordering::SeqCst);
    *srv.limited.lock().unwrap() = true;
    tokio::time::sleep(Duration::from_millis(150)).await;
    let e = deposits::deposit_status(&ctx, &symbols, &asset, &recs[0].0)
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::RateLimited, "{}", e.message);
    assert!(e.message.contains("39995"), "{}", e.message);
}
