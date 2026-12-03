//! Файл: venues/bitget/symbols_usdc_tests.rs
//! Что делает: проверяет минимум суммы пар к USDC (minOrderAmount UTA) и прежний минимум пар к USDT (minTradeUSDT
//! Classic) на записанных ответах Bitget 03.12.2026.
//! Кто вызывает: cargo test (модуль symbols_parse.rs).
//! От чего зависит: tests/data/bitget_symbols_v2_usdc_2026-12-03.json, tests/data/bitget_instruments_v3_usdc_2026-12-03.json.
//! Официально: https://www.bitget.com/docs/catalog/classic-spot-market/classic-spot-market#get-symbol-info,
//! https://www.bitget.com/docs/catalog/market-market-data/market-instruments.

use super::{classic_list, parse_list};
use rust_decimal::Decimal;
use serde_json::Value;

/// data записанных ответов Classic и UTA.
fn rows() -> (Value, Value) {
    let v2: Value = serde_json::from_str(include_str!(
        "../../../tests/data/bitget_symbols_v2_usdc_2026-12-03.json"
    ))
    .unwrap();
    let v3: Value = serde_json::from_str(include_str!(
        "../../../tests/data/bitget_instruments_v3_usdc_2026-12-03.json"
    ))
    .unwrap();
    (v2["data"].clone(), v3["data"].clone())
}

/// Минимум по записи: symbol → (поле Classic minTradeUSDT, поле UTA minOrderAmount).
fn recorded(v: &Value, symbol: &str, field: &str) -> Decimal {
    let row = v
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["symbol"] == symbol)
        .unwrap();
    row[field].as_str().unwrap().parse().unwrap()
}

#[test]
fn recorded_usdc_pairs_get_min_order_amount() {
    let (v2, v3) = rows();
    let (catalog, _skipped) = classic_list(&v2, &v3, "USDC").unwrap();
    assert!(!catalog.classic.is_empty());
    for rules in catalog.classic.values() {
        assert_eq!(rules.quote, "USDC");
        assert_eq!(
            rules.min_notional,
            Some(recorded(&v3, &rules.symbol, "minOrderAmount")),
            "{}",
            rules.symbol
        );
    }
    let btc = catalog.classic.get("BTC").unwrap();
    assert_eq!(btc.min_notional, Some(Decimal::ONE));
    // Без класса UTA пара к USDC минимума не получает (parse — только minTradeUSDT для USDT).
    let (plain, _) = parse_list(&v2, "USDC").unwrap();
    assert!(plain.values().all(|r| r.min_notional.is_none()));
}

#[test]
fn recorded_usdt_pairs_keep_min_trade_usdt() {
    let (v2, v3) = rows();
    let (catalog, _skipped) = classic_list(&v2, &v3, "USDT").unwrap();
    let (plain, _) = parse_list(&v2, "USDT").unwrap();
    assert!(!catalog.classic.is_empty());
    for (base, rules) in catalog.classic.iter() {
        assert_eq!(
            rules.min_notional,
            Some(recorded(&v2, &rules.symbol, "minTradeUSDT"))
        );
        assert_eq!(rules.min_notional, plain[base].min_notional);
    }
}
