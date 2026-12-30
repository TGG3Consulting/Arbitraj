//! Файл: venues/deep_tests/mod.rs
//! Что проверяет: решение 751 через контракт шлюза у каждой биржи — deeper (что просить) и quote_deep (сколько строк пришло, сколько
//! просили, весь ли стакан, время снимка — не позже отправки) на записанных ответах (tests/data/deep_books_2026-12-28); у Bitget
//! память адаптера от запроса не меняется. Binance серверам GitHub не отвечает — у неё пример официальной документации.
//! Кто вызывает: cargo test. От чего зависит: venues/*/mod.rs deep_test, env.rs.
mod env;

use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::json;

use crate::core::types::{Asset, OrderBook, PriceLevel, Side, VenueId};
use crate::gateway::contract::Venue;
use crate::gateway::deep_book::Deeper;
use crate::settings::scope::Scope;

use super::*;
use env::{Env, env, json_of, read};

macro_rules! ctx {
    ($e:expr, $v:ident $(, $more:ident)*) => {
        $v::ctx::Ctx {
            settings: $e.settings.clone(),
            vault: $e.vault.clone(),
            http: reqwest::Client::new(),
            journal: $e.journal.clone(),
            raw: $e.raw.clone(),
            $($more: Default::default(),)*
        }
    };
}

fn coin(t: &str) -> Asset {
    Asset { ticker: t.into(), chain: None, contract: None }
}

/// Запрос через контракт: ответ `body` → строк покупателей `rows`, весь ли стакан; в адресе — `mark`.
async fn ask(e: &Env, x: &dyn Venue, t: &str, body: String, asked: u32, (rows, whole): (usize, bool), mark: &str) {
    *e.srv.0.lock().unwrap() = (body, String::new(), None);
    let id = x.id().0;
    let snap = x.quote_deep(&crate::core::types::Pair::for_test(&coin(t), crate::core::types::Cash::Base), Side::Sell, asked).await.unwrap_or_else(|e| panic!("{id}: {}", e.message));
    let (_, uri, came) = e.srv.0.lock().unwrap().clone();
    assert!(uri.contains(mark), "{id}: {uri}");
    let (a, b) = (snap.asked().unwrap(), snap.book().unwrap());
    assert_eq!((b.bids.len(), a.rows, a.whole), (rows, asked, whole), "{id}");
    let sent = snap.taken_at();
    assert!(sent <= came.unwrap() && b.received_at == sent, "{id}: время снимка — отправка запроса");
    assert_eq!(snap.quote(Decimal::ONE).await.unwrap().at, sent, "{id}");
}

/// Ступени: снимок REST короче обычного — весь; обычный полон — просить `steps`; поток и из трёх строк ничего не доказывает.
fn steps(x: &dyn Venue, ordinary: usize, steps: &'static [u32]) {
    let id = x.id().0;
    assert_eq!(x.deeper(ordinary - 1, true), Deeper::Whole, "{id}");
    assert_eq!(x.deeper(ordinary, true), if steps.is_empty() { Deeper::Unknown } else { Deeper::Ask(steps) }, "{id}");
    assert_eq!(x.deeper(3, false), if steps.is_empty() { Deeper::Unknown } else { Deeper::Ask(steps) }, "{id}");
}

const BOOKS: &str = "deep_books_2026-12-28";

#[tokio::test]
async fn nine_venues_through_the_contract() {
    let e = env("nine").await;
    let full = |n: &str| read(&format!("{BOOKS}/{n}"));
    let pairs = |n: &str| json_of(&format!("cex_public_2026-12-24/{n}"));

    let x = mexc::Mexc::deep_test(ctx!(e, mexc, taps), "WKCUSDT");
    steps(&x, 20, &[5000]);
    ask(&e, &x, "WKC", full("mexc_WKC_5000"), 5000, (290, true), "limit=5000").await;
    // Составлено из записи: её 2000 продавцов — покупателями. MEXC больше не отдаёт, «меньше 5000» — не «весь».
    let mut v = json_of(&format!("{BOOKS}/mexc_WKC_5000"));
    v["bids"] = v["asks"].take();
    v["asks"] = json!([]);
    ask(&e, &x, "WKC", v.to_string(), 5000, (2000, false), "limit=5000").await;

    let x = binance::Binance::deep_test(ctx!(e, binance, taps), "CAKEUSDT");
    steps(&x, 20, &[1000, 5000]);
    assert_eq!(x.deeper(1000, false), Deeper::Ask(&[5000]));
    let doc = r#"{"lastUpdateId":1027024,"bids":[["4.00000000","431.00000000"]],"asks":[["4.00000200","12.00000000"]]}"#;
    ask(&e, &x, "CAKE", doc.into(), 1000, (1, true), "limit=1000").await;
    ask(&e, &x, "CAKE", doc.into(), 5000, (1, true), "limit=5000").await;

    let x = bingx::Bingx::deep_test(ctx!(e, bingx, taps), "CAKE-USDT");
    steps(&x, 100, &[1000]);
    ask(&e, &x, "CAKE", full("bingx_CAKE_1000"), 1000, (317, true), "limit=1000").await;

    let x = gate::Gate::deep_test(ctx!(e, gate, taps), "CAKE_USDT");
    // Обычный REST просит те же 100 строк: полный — глубже нечем; поток Gate — до 50, REST полнее.
    assert_eq!((x.deeper(99, true), x.deeper(100, true)), (Deeper::Whole, Deeper::Unknown));
    assert_eq!((x.deeper(3, false), x.deeper(50, false)), (Deeper::Ask(&[100]), Deeper::Ask(&[100])));
    ask(&e, &x, "CAKE", full("gate_CAKE_100"), 100, (100, false), "limit=100").await;

    let x = htx::Htx::deep_test(ctx!(e, htx), "cakeusdt", &pairs("htx_market_symbols")["data"]);
    steps(&x, 20, &[150]);
    ask(&e, &x, "CAKE", full("htx_CAKE_full"), 150, (92, true), "type=step0").await;
    assert!(!e.srv.0.lock().unwrap().1.contains("depth="), "150 строк HTX отдаёт только без depth");

    let x = poloniex::Poloniex::deep_test(ctx!(e, poloniex), "CAKE_USDT", &pairs("poloniex_markets"));
    steps(&x, 20, &[150]);
    ask(&e, &x, "CAKE", full("poloniex_CAKE_150"), 150, (23, true), "limit=150").await;

    let x = kucoin::Kucoin::deep_test(ctx!(e, kucoin, taps), "CAKE-USDT", &pairs("kucoin_symbols")["data"]);
    steps(&x, 50, &[100]);
    ask(&e, &x, "CAKE", full("kucoin_CAKE_100"), 100, (100, false), "level2_100").await;

    let x = xt::Xt::deep_test(ctx!(e, xt), "cake_usdt", &pairs("xt_symbol_cake_usdt")["result"]);
    steps(&x, 50, &[500]);
    ask(&e, &x, "CAKE", full("xt_CAKE_500"), 500, (208, true), "limit=500").await;
}

/// Bitget: 150 строк не попадают в память адаптера — её читают сигналы и покупка (quote_rest кладёт, quote_deep — нет).
#[tokio::test]
async fn bitget_memory_is_not_touched() {
    let e = env("bitget").await;
    for (n, v) in [("feed.stale_after_ms", 30000), ("venue.book_stale_ms", 30000)] {
        e.settings.set(n, Scope::Venue("bitget".into()), Some(json!(v)), "тест").await.unwrap();
    }
    let x = bitget::Bitget::deep_test(ctx!(e, bitget), "CAKEUSDT", &json_of("cex_public_2026-12-24/bitget_symbols")["data"]);
    steps(&x, 15, &[150]);
    let one = |p: i64| PriceLevel { price: Decimal::new(p, 3), qty: Decimal::ONE };
    x.deep_put(OrderBook {
        venue: VenueId("bitget".into()),
        asset: coin("CAKE"),
        bids: vec![one(1890)],
        asks: vec![one(1900)],
        exchange_time: None,
        received_at: Utc::now(),
        cash: crate::core::types::Cash::Base,
    });
    ask(&e, &x, "CAKE", read(&format!("{BOOKS}/bitget_CAKE_150")), 150, (150, false), "limit=150").await;
    let calc = x.quote_snapshot(&crate::core::types::Pair::for_test(&coin("CAKE"), crate::core::types::Cash::Base), Side::Sell).await.unwrap();
    let sale = crate::gateway::patience::exec_scope(x.quote_snapshot(&crate::core::types::Pair::for_test(&coin("CAKE"), crate::core::types::Cash::Base), Side::Sell)).await.unwrap();
    for s in [calc, sale] {
        assert_eq!(s.book().unwrap().bids, vec![one(1890)], "в памяти — кадр потока");
        assert!(s.asked().is_none());
    }
}

/// Пять бирж, где глубже нечем: запроса нет, а снимок REST короче запрошенного — стакан весь.
#[tokio::test]
async fn five_venues_have_nothing_deeper() {
    let e = env("five").await;
    let all: Vec<(Box<dyn Venue>, usize)> = vec![
        (Box::new(bybit::Bybit::new(ctx!(e, bybit, taps, private))), 1000),
        (Box::new(okx::Okx::new(ctx!(e, okx))), 400),
        (Box::new(coinex::CoinEx::new(ctx!(e, coinex))), 50),
        // REST Kraken отдаёт не больше 500 строк при потоке 1000: 500 — ещё не весь.
        (Box::new(kraken::Kraken::new(ctx!(e, kraken, lane))), 500),
        (Box::new(phemex::Phemex::new(ctx!(e, phemex))), 30),
    ];
    for (x, ordinary) in &all {
        steps(x.as_ref(), *ordinary, &[]);
        assert!(x.quote_deep(&crate::core::types::Pair::for_test(&coin("CAKE"), crate::core::types::Cash::Base), Side::Sell, 5000).await.is_err());
    }
}
