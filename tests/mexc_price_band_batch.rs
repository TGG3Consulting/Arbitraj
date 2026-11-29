//! Файл: tests/mexc_price_band_batch.rs
//! Что проверяет: дополнение решения 392 (29.11.2026, живой случай «коридор цены не прочитан (RateLimited: MEXC
//! /api/v3/ticker/price, 62 из 70)»):
//! - разбор ответа Symbol Price Ticker без symbol (массив {symbol, price}) — на ПРИМЕРЕ ОФИЦИАЛЬНОЙ ДОКУМЕНТАЦИИ
//!   (из документации, не запись: живой записи ответа всех пар в tests/data нет — docs/TASKS.md «нужна запись»);
//! - gateway/ref_prices.rs: одновременные чтения — один запрос; в пределах срока — из кэша; после срока — новый;
//!   сбой запроса в кэш не пишется (часы tokio на паузе — время двигает тест);
//! - venues/mexc/ip_weight.rs background_budget: фон оставляет место одному запросу коридора (вес 10), но не
//!   блокируется навсегда при малом бюджете.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::gateway::ref_prices, arb::venues::mexc::{price_band, ip_weight}.
//! Моков нет — чистые функции и кэш; запрос — замыкание теста, отдающее разобранный пример документации.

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
fn background_leaves_room_for_band_request() {
    assert_eq!(ip_weight::weight("/api/v3/ticker/price"), Some(10));
    // Живой бюджет 70: фон (снимок depth, вес 3) — не выше 60, коридору остаётся 10.
    assert_eq!(ip_weight::background_budget(70, 3), 60);
    // Справочник (25) при бюджете 30 — запас урезан до 5, фон помещается.
    assert_eq!(ip_weight::background_budget(30, 25), 25);
    // Бюджет равен весу — без запаса (как раньше).
    assert_eq!(ip_weight::background_budget(3, 3), 3);
}
