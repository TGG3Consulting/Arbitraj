//! Файл: tests/kraken_public_623.rs
//! Что делает: адаптер Kraken на публичной записи 24.12.2026 (tests/data/cex_public_2026-12-24, решение 623):
//! правила пары SOL/USDT и чек-сумма стакана на каждом кадре.
//! Вынесено из tests/kraken_real_data.rs. Моков нет.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::kraken, tests/cex_public_common.

mod cex_public_common;

use rust_decimal::Decimal;
use serde_json::Value;

use arb::core::types::Side;
use arb::venues::kraken::depth::{self, Msg};
use arb::venues::kraken::local_book::{Applied, LocalBook};
use arb::venues::kraken::{order_rules, symbols};

/// Тело записи как JSON. Паникует, если файла нет.
fn json(file: &str) -> Value {
    let t = cex_public_common::read(file).expect("файл записи");
    serde_json::from_str(&t).expect("JSON")
}

/// result ответа спот REST из записи (error пустой).
fn result(file: &str) -> Value {
    let mut v = json(file);
    assert_eq!(v["error"], serde_json::json!([]), "{file}: error не пустой");
    v.as_object_mut().unwrap().remove("result").unwrap()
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
fn asset_pairs_sol_usdt() {
    let (map, skipped) = symbols::parse_list(&result("kraken_asset_pairs.json"), "USDT").unwrap();
    assert!(skipped.is_empty(), "{skipped:?}");
    // CAKE/USDT у Kraken нет (24.12.2026 — только CAKE/USD и CAKE/EUR): правила — на SOL/USDT.
    assert!(!map.contains_key("CAKE"));
    let r = &map["SOL"];
    assert!(r.tradable() && r.tick_size > Decimal::ZERO, "{r:?}");
    let ok = order_rules::check_rules(r, Side::Sell, d("100"), d("2.5"), "IOC");
    assert!(ok.is_ok(), "{ok:?}");
}

#[test]
fn book_frames_checksum() {
    let (map, _) = symbols::parse_list(&result("kraken_asset_pairs.json"), "USDT").unwrap();
    let r = &map["SOL"];
    let mut lb = LocalBook::new(10, r.price_decimals, r.lot_decimals);
    let mut changed = 0;
    for f in frames("kraken_book.jsonl") {
        if let Msg::Book(rows) = depth::parse(&f) {
            for row in rows {
                assert_eq!(lb.apply(&row.unwrap()), Applied::Changed);
                changed += 1;
            }
        }
    }
    assert!(changed > 1);
}
