//! Файл: tests/deep_venues_751.rs
//! Что делает: решение 751 на настоящих адаптерах девяти бирж — запрос самого полного стакана уходит с официальным пределом, а
//! записанный ответ биржи (tests/data/deep_books_2026-12-28, публичные стаканы 28.12.2026) разбирается целиком: сколько строк
//! пришло, порядок цен. Binance серверам GitHub не отвечает (HTTP 451) — у неё проверяется только запрос, ответ — пример
//! официальной документации (шапка venues/binance/book_print.rs).
//! Кто вызывает: cargo test. От чего зависит: arb::venues, локальный HTTP-сервер.
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use arb::core::types::{Asset, OrderBook};
use arb::gateway::errors::GatewayResult;
use arb::settings::{store::Store, value::Scope};
use arb::storage::{db::Db, journal::Journal, raw_log::RawLog};
use axum::extract::{OriginalUri, State};
use serde_json::json;

const DATA: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/deep_books_2026-12-28");

/// Сервер: последний запрос и тело ответа.
#[derive(Clone, Default)]
struct Srv {
    asked: Arc<Mutex<String>>,
    body: Arc<Mutex<String>>,
}

struct Env {
    settings: Store,
    journal: Journal,
    raw: RawLog,
    vault: arb::secrets::Vault,
    srv: Srv,
}

fn record(name: &str) -> String {
    use std::io::Read;
    let mut text = String::new();
    let file = std::fs::File::open(format!("{DATA}/{name}.json.gz")).unwrap();
    flate2::read::GzDecoder::new(file).read_to_string(&mut text).unwrap();
    text
}

fn coin(t: &str) -> Asset {
    Asset { ticker: t.into(), chain: None, contract: None }
}

async fn env() -> Env {
    let p = std::env::temp_dir().join(format!("arb-751-venues-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&p);
    std::fs::create_dir_all(&p).unwrap();
    let db = Db::open(&p.join("t.sqlite")).unwrap();
    let (changes, _) = tokio::sync::broadcast::channel(64);
    let (jtx, _) = tokio::sync::broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let settings = Store::load(db, changes, journal.clone()).await.unwrap();
    let srv = Srv::default();
    let app = axum::Router::new()
        .fallback(async |State(s): State<Srv>, OriginalUri(uri): OriginalUri| {
            *s.asked.lock().unwrap() = uri.to_string();
            ([("content-type", "application/json")], s.body.lock().unwrap().clone())
        })
        .with_state(srv.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    for (n, v) in [("http.timeout_ms", 5000), ("http.body_idle_ms", 5000), ("http.total_ms", 10000), ("http.max_body_bytes", 10_000_000)] {
        settings.set(n, Scope::Global, Some(json!(v)), "тест").await.unwrap();
    }
    for x in ["mexc", "binance", "bingx", "xt", "bitget", "htx", "poloniex", "kucoin", "gate"] {
        for (n, v) in [("venue.rest_url", json!(url)), ("venue.quote_asset", json!("USDT"))] {
            settings.set(n, Scope::Venue(x.into()), Some(v), "тест").await.unwrap();
        }
    }
    let raw = RawLog::start(p.join("raw"), settings.clone());
    Env { settings, journal, raw, vault: arb::secrets::Vault::locked(p.join("secrets.enc")), srv }
}

/// Окружение адаптера; у части бирж есть приёмники окон (taps).
macro_rules! ctx {
    ($e:expr, $v:ident $(, $taps:ident)?) => {
        arb::venues::$v::ctx::Ctx {
            settings: $e.settings.clone(),
            vault: $e.vault.clone(),
            http: reqwest::Client::new(),
            journal: $e.journal.clone(),
            raw: $e.raw.clone(),
            $($taps: Default::default(),)?
        }
    };
}

/// Запрос ушёл с `query`, стакан — `bids` и `asks` строк от лучшей цены.
fn check(e: &Env, got: GatewayResult<OrderBook>, query: &str, (bids, asks): (usize, usize)) {
    let asked = e.srv.asked.lock().unwrap().clone();
    let (_, q) = asked.split_once('?').unwrap();
    let have: HashMap<&str, &str> = q.split('&').filter_map(|x| x.split_once('=')).collect();
    let want: HashMap<&str, &str> = query.split('&').filter_map(|x| x.split_once('=')).collect();
    assert_eq!(have, want, "{asked}");
    let b = got.unwrap();
    assert_eq!((b.bids.len(), b.asks.len()), (bids, asks), "{asked}");
    assert!(b.bids.windows(2).all(|w| w[0].price > w[1].price), "{asked}");
    assert!(b.asks.windows(2).all(|w| w[0].price < w[1].price), "{asked}");
}

#[tokio::test]
async fn nine_venues_ask_the_official_maximum() {
    let e = env().await;
    let say = |name: &str| *e.srv.body.lock().unwrap() = record(name);

    use arb::venues::{binance, bingx, bitget, gate, htx, kucoin, mexc, poloniex, xt};
    let c = ctx!(e, mexc, taps);
    assert_eq!(mexc::book_print::DEEP_LEVELS, [5000]);
    say("mexc_WKC_5000");
    let got = mexc::book_print::snapshot_rows(&c, &coin("WKC"), 5000).await;
    // Продавцов пришло ровно 2000 при limit = 5000: «меньше, чем просили» у MEXC — ещё не «весь стакан» (DEEP_SEEN).
    check(&e, got, "symbol=WKCUSDT&limit=5000", (290, mexc::book_print::DEEP_SEEN as usize));

    let c = ctx!(e, binance, taps);
    assert_eq!(binance::book_print::DEEP_LEVELS, [1000, 5000]);
    for n in [1000, 5000] {
        *e.srv.body.lock().unwrap() = r#"{"lastUpdateId":1027024,"bids":[["4.00000000","431.00000000"]],"asks":[["4.00000200","12.00000000"]]}"#.into();
        let got = binance::book_print::snapshot_rows(&c, &coin("CAKE"), n).await;
        check(&e, got, &format!("symbol=CAKEUSDT&limit={n}"), (1, 1));
    }

    let c = ctx!(e, bingx, taps);
    assert_eq!(bingx::book_print::DEEP_LEVELS, [1000]);
    say("bingx_CAKE_1000");
    let got = bingx::book_print::snapshot_rows(&c, &coin("CAKE"), 1000).await;
    check(&e, got, "symbol=CAKE-USDT&limit=1000", (317, 1000));

    let c = ctx!(e, bitget);
    assert_eq!(bitget::rest_book::DEEP_LEVELS, [150]);
    say("bitget_XTER_150");
    let got = bitget::rest_book::snapshot_rows(&c, "XTERUSDT", &coin("XTER"), 150).await;
    check(&e, got, "symbol=XTERUSDT&type=step0&limit=150", (42, 150));

    let c = ctx!(e, htx);
    assert_eq!(htx::book_print::DEEP_LEVELS, [150]);
    say("htx_CAKE_full");
    let got = htx::book_print::snapshot_depth(&c, "cakeusdt", &coin("CAKE"), None).await;
    check(&e, got, "symbol=cakeusdt&type=step0", (92, 150));

    let c = ctx!(e, poloniex);
    assert_eq!(poloniex::book_print::DEEP_LEVELS, [150]);
    say("poloniex_DEOD_150");
    let got = poloniex::book_print::snapshot_rows(&c, "DEOD_USDT", &coin("DEOD"), 150).await;
    check(&e, got, "limit=150", (62, 101));

    let c = ctx!(e, kucoin, taps);
    assert_eq!(kucoin::book_print::DEEP_LEVELS, [100]);
    say("kucoin_CAKE_100");
    let got = kucoin::book_print::snapshot_size(&c, "CAKE-USDT", &coin("CAKE"), 100).await;
    check(&e, got, "symbol=CAKE-USDT", (100, 100));
    assert!(e.srv.asked.lock().unwrap().contains("/orderbook/level2_100?"));

    let c = ctx!(e, gate, taps);
    assert_eq!(gate::book_version::DEEP_LEVELS, [100]);
    say("gate_XTER_100");
    let got = gate::book_version::snapshot_rows(&c, &coin("XTER"), 100).await;
    check(&e, got, "currency_pair=XTER_USDT&limit=100", (55, 100));

    // XT: пара — из справочника; запрос адаптера целиком (quote_deep) — tests/deep_book_751.rs.
    let c = ctx!(e, xt);
    assert_eq!(xt::book_version::DEEP_LEVELS, [500]);
    say("xt_CAKE_500");
    let v: serde_json::Value = serde_json::from_str(&record("xt_CAKE_500")).unwrap();
    let b = xt::book_version::rest_book(&c, &v["result"], &coin("CAKE")).unwrap();
    assert_eq!((b.bids.len(), b.asks.len()), (208, 245));
}

/// Обычный запрос прежний: столько же строк, те же параметры.
#[tokio::test]
async fn the_ordinary_request_is_unchanged() {
    let e = env().await;
    for (x, n) in [("mexc", 20), ("htx", 20), ("gate", 50)] {
        e.settings.set("venue.depth_levels", Scope::Venue(x.into()), Some(json!(n)), "тест").await.unwrap();
    }
    let say = |name: &str| *e.srv.body.lock().unwrap() = record(name);
    use arb::venues::{gate, htx, mexc};
    say("mexc_WKC_20");
    check(&e, mexc::book_print::snapshot(&ctx!(e, mexc, taps), &coin("WKC")).await, "symbol=WKCUSDT&limit=20", (20, 20));
    say("htx_CAKE_20");
    check(&e, htx::book_print::snapshot(&ctx!(e, htx), "cakeusdt", &coin("CAKE")).await, "symbol=cakeusdt&depth=20&type=step0", (20, 20));
    say("gate_CAKE_50");
    check(&e, gate::book_version::snapshot(&ctx!(e, gate, taps), &coin("CAKE")).await, "currency_pair=CAKE_USDT&limit=50", (50, 50));
}

/// XT: продажа ждёт в общем темпе снимков только первого из очереди, а не всю очередь.
#[tokio::test]
async fn xt_sale_does_not_wait_for_the_snapshot_queue() {
    let e = env().await;
    e.settings.set("venue.depth_snapshot_per_sec", Scope::Venue("xt".into()), Some(json!(10)), "тест").await.unwrap();
    e.settings.set("venue.depth_snapshot_limit", Scope::Venue("xt".into()), Some(json!(500)), "тест").await.unwrap();
    *e.srv.body.lock().unwrap() = record("xt_CAKE_500");
    let c = ctx!(e, xt);
    let (tx, mut rx) = tokio::sync::mpsc::channel(64);
    for _ in 0..20 {
        arb::venues::xt::snapshots::request(&c, "cake_usdt".into(), None, tx.clone());
    }
    tokio::time::sleep(std::time::Duration::from_millis(30)).await;
    let t = std::time::Instant::now();
    arb::venues::xt::snapshots::turn(&c).await;
    // Очередь на 2 с; место продажи — не дальше двух пауз по 100 мс (с запасом на машину прогона).
    assert!(t.elapsed() < std::time::Duration::from_millis(1000), "{:?}", t.elapsed());
    for _ in 0..20 {
        rx.recv().await.unwrap().1.unwrap();
    }
}
