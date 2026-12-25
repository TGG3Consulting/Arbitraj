//! Файл: tests/limits_entry_662.rs
//! Что проверяет: решение 662 — множители правила исполнения Binance PRICE_RANGE в предпроверке покупки (контракт price_band).
//! ВСЕ ОТВЕТЫ СОСТАВЛЕНЫ ПО ФОРМАТУ официальной документации (rest-api.md: exchangeInfo, executionRules, referencePrice, avgPrice).
//!
//! Кто вызывает: cargo test. От чего зависит: tests/limits_662_common, tests/common/lost_reply_619.rs, arb::venues::binance.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod limits_662_common;

use std::collections::HashSet;
use std::time::Instant;

use arb::gateway::price_band::PriceBand;
use arb::settings::value::Scope;
use arb::venues::binance::{exec_rules, price_band, symbols::Symbols, symbols_parse};
use limits_662_common::*;
use serde_json::{Value, json};

/// Справочник с парой FAR; filter — есть ли у неё PERCENT_PRICE_BY_SIDE (от 0,2 до 5 опорных цен).
fn symbols(filter: bool) -> Symbols {
    let f = json!({"filterType": "PERCENT_PRICE_BY_SIDE", "bidMultiplierUp": "5", "bidMultiplierDown": "0.2",
                   "askMultiplierUp": "5", "askMultiplierDown": "0.2", "avgPriceMins": 5});
    let s = Symbols::default();
    let spot = HashSet::from(["SPOT".to_string()]);
    let extra = if filter { vec![f] } else { vec![] };
    s.load(symbols_parse::parse_list(&far_info(extra), "USDT", &spot).unwrap(), chrono::Utc::now());
    s
}

fn rules() -> Value {
    json!({"symbolRules": [{"symbol": FAR, "rules": [{"ruleType": "PRICE_RANGE", "bidLimitMultUp": "1.2",
           "bidLimitMultDown": "0.8", "askLimitMultUp": "1.1", "askLimitMultDown": "0.9"}]}]})
}

fn sides(b: &PriceBand) -> [Option<String>; 4] {
    [b.buy_max, b.buy_min, b.sell_max, b.sell_min].map(|v| v.map(|v| v.normalize().to_string()))
}

#[tokio::test]
async fn range_multipliers_tighten_the_band_on_the_same_reference_price() {
    let e = lost::env("entry", "binance", &[], &binance_settings()).await;
    let c = crate::ctx_619!(binance, e, taps);
    let at = Scope::Venue("binance".into());
    e.settings.set("venue.symbols_stale_s", at, Some(json!(60)), "тест").await.unwrap();
    let reference = "GET /api/v3/referencePrice?";
    e.srv.on(reference, Some((200, json!({"symbol": FAR, "referencePrice": "1", "timestamp": 1}))));
    e.srv.on("GET /api/v3/avgPrice?", Some((200, json!({"mins": 5, "price": "2", "closeTime": 1}))));
    let want = |v: [&str; 4]| v.map(|x| Some(x.to_string()));
    let s = symbols(true);
    // Правил нет — границы только фильтра, как раньше.
    let b = price_band::read(&c, &s, "FAR").await.unwrap().unwrap();
    assert_eq!(sides(&b), want(["5", "0.2", "5", "0.2"]));
    assert!(!b.note.contains("PRICE_RANGE"), "{}", b.note);
    s.exec.load(exec_rules::parse(&rules()).unwrap(), Instant::now());
    let before = e.srv.hits("GET ");
    let b = price_band::read(&c, &s, "FAR").await.unwrap().unwrap();
    assert_eq!(sides(&b), want(["1.2", "0.8", "1.1", "0.9"]));
    assert!(b.note.contains("PRICE_RANGE"), "{}", b.note);
    assert_eq!(e.srv.hits("GET ") - before, 2, "те же два запроса: референсная и средняя");
    // Референсной цены нет: фильтр — от средней 2, правило на среднюю не переходит.
    e.srv.on(reference, Some((200, json!({"symbol": FAR, "referencePrice": null, "timestamp": 1}))));
    let b = price_band::read(&c, &s, "FAR").await.unwrap().unwrap();
    assert_eq!(sides(&b), want(["10", "0.4", "10", "0.4"]));
    // Пара только с PRICE_RANGE — ни запроса, ни границы, как раньше.
    let only = symbols(false);
    only.exec.load(exec_rules::parse(&rules()).unwrap(), Instant::now());
    let before = e.srv.hits("GET ");
    assert!(price_band::read(&c, &only, "FAR").await.unwrap().is_none());
    assert_eq!(e.srv.hits("GET "), before);
}
