//! Файл: tests/phemex_products_623.rs
//! Что делает: справочник пар и монет Phemex (GET /public/products) на публичной записи 24.12.2026
//! (tests/data/cex_public_2026-12-24, решение 623): пары разбираются, пропущены ровно две — снятые с торгов, чьих монет нет в
//! currencies[]. Вынесено из tests/phemex_real_data.rs.
//! Кто вызывает: cargo test. От чего зависит: arb::venues::phemex, tests/cex_public_common.

mod cex_public_common;

use rust_decimal::Decimal;
use serde_json::Value;

use arb::venues::phemex::symbols;

#[test]
fn products_parse_live() {
    let text = cex_public_common::read("phemex_products.json").expect("файл записи");
    let answer: Value = serde_json::from_str(&text).expect("JSON");
    assert_eq!(answer["code"], 0, "ответ не успешный");
    let raw = &answer["data"];
    let p = symbols::parse_products(raw, "USDT", "Listed").unwrap();
    let cake = p.pairs.get("CAKE").expect("sCAKEUSDT");
    assert_eq!(cake.symbol, "sCAKEUSDT");
    assert!(cake.tick_size > Decimal::ZERO && cake.step_size > Decimal::ZERO);
    assert!(p.scales.contains_key("USDT"));
    // Запись 24.12.2026: монет GNO и USN нет в currencies[], их пары сняты с торгов (Delisted) — пропущены ровно они.
    assert_eq!(p.skipped.len(), 2, "{:?}", p.skipped);
    for (c, why) in ["GNO", "USN"].into_iter().zip(&p.skipped) {
        let pair = format!("s{c}USDT");
        assert!(why.starts_with(&pair) && why.ends_with(&format!("нет valueScale монеты {c}")), "{why}");
        let row = raw["products"].as_array().unwrap().iter().find(|x| x["symbol"] == pair.as_str()).unwrap();
        assert_eq!(row["status"], "Delisted");
    }
}
