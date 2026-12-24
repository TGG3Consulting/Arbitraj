//! Файл: tests/ticker_units_622.rs
//! Что проверяет: решение 622 (К24) на записях бирж: единица тикера для экрана «Монеты» (core/ticker_unit_view.rs) и
//! опечатка в venue.ticker_units (core/ticker_units_typo.rs). Записи: Phemex /public/products
//! (tests/data/floki_phemex_2026-12-15), Binance capital/config/getall (tests/data/binance_wallet_denomination).
//! Кто вызывает: cargo test. Моков нет.

use std::collections::HashSet;

use arb::core::ticker_unit::Basis;
use arb::core::ticker_unit_view::shown;
use arb::core::ticker_units_typo::unknown;
use arb::settings::ticker_units::{parse, parse_line};
use rust_decimal::Decimal;
use serde_json::{Value, json};

fn read(rel: &str) -> Value {
    let p = format!("{}/tests/data/{rel}", env!("CARGO_MANIFEST_DIR"));
    serde_json::from_str(&std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"))).unwrap()
}

/// Тикеры Phemex из записи — в верхнем регистре, как сверяет ядро.
fn phemex() -> HashSet<String> {
    let v = read("floki_phemex_2026-12-15/v_public_products_extract.json");
    let rows = v["currencies"].as_array().unwrap();
    rows.iter().map(|c| c["currency"].as_str().unwrap().to_uppercase()).collect()
}

#[test]
fn typo_is_found_and_a_right_ticker_is_not() {
    let known = phemex();
    assert!(known.contains("1000FLOKI"));
    let rows = parse(&json!(["1000floki=1000", "1000FLOKY=1000"])).unwrap();
    let bad = unknown(rows.keys(), &known);
    assert_eq!(bad.into_iter().collect::<Vec<_>>(), ["1000FLOKY"]);
}

#[test]
fn unit_is_shown_with_its_source() {
    // Владелец: 1000FLOKI = 1000 токенов.
    let (_, per_raw) = parse_line("1000FLOKI=1000").unwrap();
    let u = shown(&Basis::Owner(per_raw), None, true).unwrap();
    assert_eq!((u.basis, u.tokens), ("owner", Some(Decimal::from(1000))));
    assert_eq!(json!(u), json!({"basis": "owner", "tokens": "1000"}));
    // API: 1MBABYDOGE у Binance — denomination из записи.
    let rows = read("binance_wallet_denomination/getall.json");
    assert_eq!(rows[0]["coin"], "1MBABYDOGE");
    let nets = rows[0]["networkList"].as_array().unwrap();
    let n = nets.iter().find(|n| n["network"] == "BSC").unwrap()["denomination"].as_u64().unwrap();
    let u = shown(&Basis::Api, Some(Decimal::ONE / Decimal::from(n)), true).unwrap();
    assert_eq!((u.basis, u.tokens), ("api", Some(Decimal::from(n))));
    // Не подтверждена — числа нет.
    let u = shown(&Basis::Unconfirmed, None, true).unwrap();
    assert_eq!((u.basis, u.tokens), ("unconfirmed", None));
}

#[test]
fn plain_ticker_shows_nothing() {
    assert_eq!(shown(&Basis::Plain, None, true), None);
    assert_eq!(shown(&Basis::Unknown, None, false), None);
    // Единица 1 у тикера без цифр — показывать нечего; у «цифры + символ» — подтверждение владельца видно.
    assert_eq!(shown(&Basis::Owner(Decimal::ONE), None, false), None);
    assert_eq!(shown(&Basis::Owner(Decimal::ONE), None, true).unwrap().tokens, Some(Decimal::ONE));
}
