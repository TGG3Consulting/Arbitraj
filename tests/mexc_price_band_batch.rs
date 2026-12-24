//! Файл: tests/mexc_price_band_batch.rs
//! Что проверяет: дополнение решения 392 (29.11.2026, живой случай «коридор цены не прочитан (RateLimited: MEXC
//! /api/v3/ticker/price, 62 из 70)»):
//! - разбор ответа Symbol Price Ticker без symbol (массив {symbol, price}) — на ПРИМЕРЕ ОФИЦИАЛЬНОЙ ДОКУМЕНТАЦИИ
//!   и на живом ответе всех пар 24.12.2026;
//! - gateway/ref_prices.rs: одновременные чтения — один запрос; в пределах срока — из кэша; после срока — новый;
//!   сбой запроса в кэш не пишется (часы tokio на паузе — время двигает тест);
//! - venues/mexc/ip_weight.rs: окно веса — на путь (лимит MEXC — на эндпоинт, general-info): заполненный снимками
//!   /api/v3/depth не мешает запросу коридора /api/v3/ticker/price.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::gateway::ref_prices, arb::venues::mexc::{price_band, ip_weight}.
//! Моков нет — чистые функции и кэш; запрос — замыкание теста, отдающее разобранный пример документации.

mod cex_public_common;

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::json;

use arb::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use arb::gateway::ref_prices::RefPrices;
use arb::venues::mexc::{ip_weight, price_band};

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// Пример ответа без symbol из документации (Symbol Price Ticker, «Response», вторая форма) — разобранный.
fn doc_prices() -> GatewayResult<HashMap<String, Decimal>> {
    price_band::all_prices(&json!([
        {"symbol": "BTCUSDT", "price": "6.65"},
        {"symbol": "ETHUSDT", "price": "5.65"}
    ]))
}

#[test]
fn all_prices_from_doc_example() {
    let m = doc_prices().unwrap();
    assert_eq!(m.len(), 2);
    assert_eq!(m["BTCUSDT"], d("6.65"));
    assert_eq!(m["ETHUSDT"], d("5.65"));
    // Чужая запись без цены или с нулём не мешает остальным; не массив — ошибка.
    let m = price_band::all_prices(&json!([
        {"symbol": "AUSDT", "price": "0"},
        {"symbol": "BUSDT"},
        {"symbol": "CUSDT", "price": "1.5"}
    ]))
    .unwrap();
    assert_eq!(m.keys().collect::<Vec<_>>(), vec!["CUSDT"]);
    let e = price_band::all_prices(&json!({"symbol": "BTCUSDT", "price": "184.34"})).unwrap_err();
    assert_eq!(e.code, ErrorCode::BadResponse, "{}", e.message);
}

/// Живой ответ всех пар (24.12.2026, tests/data/cex_public_*): разобраны все строки с ценой больше нуля, потерь нет.
#[test]
fn all_prices_from_live_reply() {
    let v: serde_json::Value = serde_json::from_str(&cex_public_common::read("mexc_ticker_price_all.json").unwrap()).unwrap();
    let rows = v.as_array().expect("массив");
    let priced = rows.iter().filter(|r| r["price"].as_str().is_some_and(|p| d(p) > Decimal::ZERO)).count();
    let m = price_band::all_prices(&v).unwrap();
    assert!(priced > 1_000, "пар с ценой {priced}");
    assert_eq!(m.len(), priced);
    assert!(m.contains_key("BTCUSDT") && m.contains_key("CAKEUSDT"));
}

#[tokio::test(start_paused = true)]
async fn one_request_for_all_prechecks_within_age() {
    let cache = Arc::new(RefPrices::new());
    let n = Arc::new(AtomicUsize::new(0));
    let age = Duration::from_millis(10_000);
    let read = |c: Arc<RefPrices>, n: Arc<AtomicUsize>| async move {
        c.get(age, || async {
            n.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(50)).await;
            doc_prices()
        })
        .await
    };
    // Пять одновременных предпроверок — один запрос.
    let hs: Vec<_> = (0..5)
        .map(|_| tokio::spawn(read(cache.clone(), n.clone())))
        .collect();
    for h in hs {
        assert_eq!(h.await.unwrap().unwrap().prices["BTCUSDT"], d("6.65"));
    }
    assert_eq!(n.load(Ordering::SeqCst), 1);
    // В пределах срока — из кэша.
    tokio::time::advance(Duration::from_millis(9_000)).await;
    read(cache.clone(), n.clone()).await.unwrap();
    assert_eq!(n.load(Ordering::SeqCst), 1);
    // Срок истёк (возраст — от отправки запроса) — новый запрос.
    tokio::time::advance(Duration::from_millis(1_100)).await;
    read(cache.clone(), n.clone()).await.unwrap();
    assert_eq!(n.load(Ordering::SeqCst), 2);
    // Сбой в кэш не пишется: после истечения срока сбой, следующий — снова запрос.
    tokio::time::advance(Duration::from_millis(10_100)).await;
    let e = cache
        .get(age, || async {
            Err::<HashMap<String, Decimal>, _>(GatewayError::new(
                ErrorCode::RateLimited,
                None,
                "нет места",
            ))
        })
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::RateLimited);
    read(cache.clone(), n.clone()).await.unwrap();
    assert_eq!(n.load(Ordering::SeqCst), 3);
}

#[test]
fn windows_of_different_paths_do_not_block_each_other() {
    // General Info → Limits: «Each endpoint with IP limits has an independent 300 every 10 second limit.» — окно на путь.
    // Единственный тест этого файла, трогающий окна ограничителя (окна — общие на процесс).
    let now = tokio::time::Instant::now();
    assert_eq!(ip_weight::weight("/api/v3/ticker/price"), Some(10));
    // Бюджет 70: /api/v3/depth заполнен фоном до предела (снимки быстрого стакана, вес 3 × 23 = 69).
    for _ in 0..23 {
        assert!(ip_weight::take(now, "/api/v3/depth", 3, 70, false).is_none());
    }
    assert!(
        ip_weight::take(now, "/api/v3/depth", 3, 70, false).is_some(),
        "depth — ждать"
    );
    // Коридор цены — своё окно: место есть (раньше — «62 из 70», RateLimited).
    assert!(ip_weight::take(now, "/api/v3/ticker/price", 10, 70, false).is_none());
    assert_eq!(ip_weight::used("/api/v3/ticker/price"), 10);
    assert_eq!(ip_weight::used("/api/v3/depth"), 69);
    assert_eq!(ip_weight::used("/api/v3/exchangeInfo"), 0);
}
