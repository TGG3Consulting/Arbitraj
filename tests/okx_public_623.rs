//! Файл: tests/okx_public_623.rs
//! Что делает: адаптер OKX на публичной записи 24.12.2026 (tests/data/cex_public_2026-12-24, решение 623):
//! правила пары SOL-USDT, кадры books5 и непрерывность books.
//! Вынесено из tests/okx_real_data.rs. Моков нет.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::okx, tests/cex_public_common.

mod cex_public_common;

use rust_decimal::Decimal;
use serde_json::Value;

use arb::core::types::Side;
use arb::venues::okx::depth::{self, Msg};
use arb::venues::okx::local_book::{Applied, LocalBook};
use arb::venues::okx::{order_rules, symbols};

/// data ответа REST из записи (code = "0"). Паникует, если файла нет.
fn data(file: &str) -> Value {
    let t = cex_public_common::read(file).expect("файл записи");
    let mut v: Value = serde_json::from_str(&t).expect("JSON");
    assert_eq!(v["code"], "0", "{file}: code не 0");
    v.as_object_mut().unwrap().remove("data").unwrap()
}

/// Строки записи WebSocket (по кадру на строку).
fn frames(file: &str) -> Vec<String> {
    let t = cex_public_common::read(file).expect("файл записи");
    t.lines()
        .filter(|l| !l.trim().is_empty())
        .map(str::to_string)
        .collect()
}

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

#[test]
fn instruments_sol_rules() {
    let (map, skipped) = symbols::parse_list(&data("okx_instruments_spot.json"), "USDT").unwrap();
    assert!(skipped.is_empty(), "{skipped:?}");
    // CAKE-USDT у OKX на 24.12.2026 нет — правила на SOL-USDT.
    assert!(!map.contains_key("CAKE"));
    let sol = &map["SOL"];
    assert_eq!(sol.symbol, "SOL-USDT");
    assert!(sol.tradable(), "{}", sol.state);
    // Покупка: количество вниз до lotSz, цена вниз до tickSz; продажа — цена вверх; GTC-подобный тип — отказ.
    let (q, p) =
        order_rules::check_rules(sol, Side::Buy, d("10.123456789"), d("1.89199"), "ioc").unwrap();
    assert!(q <= d("10.123456789") && p <= d("1.89199"));
    let (_, ps) = order_rules::check_rules(sol, Side::Sell, d("10"), d("1.89101"), "ioc").unwrap();
    assert!(ps >= d("1.89101"));
    assert!(order_rules::check_rules(sol, Side::Buy, d("10"), d("1.8"), "limit").is_err());
}

#[test]
fn ws_books_frames() {
    let mut n5 = 0;
    for f in frames("okx_books5.jsonl") {
        if let Msg::Depth(d) = depth::parse(&f) {
            assert!(d.snapshot && d.bids.len() <= 5 && d.asks.len() <= 5);
            n5 += 1;
        }
    }
    assert!(n5 > 0, "в записи books5 нет кадров стакана");
    // books: снимок и изменения подряд — без разрывов prevSeqId.
    let mut lb = LocalBook::default();
    let mut changed = 0;
    for f in frames("okx_books.jsonl") {
        if let Msg::Depth(d) = depth::parse(&f) {
            match lb.apply(&d) {
                Applied::Gap(why) => panic!("разрыв на живой записи: {why}"),
                Applied::Changed => changed += 1,
                Applied::Repeat => {}
            }
        }
    }
    assert!(changed > 1 && lb.version().is_some());
    let (bids, asks) = lb.top(400);
    assert!(bids[0].price < asks[0].price);
}
