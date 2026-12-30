//! Файл: tests/limits_exec_rules_662.rs
//! Что проверяет: решение 662, Binance. ВСЕ ОТВЕТЫ СОСТАВЛЕНЫ ПО ФОРМАТУ официальной документации (rest-api.md, filters.md):
//! - правила исполнения executionRules: разбор, фоновое чтение, сбой (справочник пар и прежние правила целы до срока);
//! - ручные кнопки: лучший покупатель в диапазоне — не остановлены, вне — остановлены; нет правила или референсной цены — как раньше.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/limits_662_common, tests/common/lost_reply_619.rs, arb::venues::binance.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod limits_662_common;

use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use arb::gateway::contract::Venue;
use arb::settings::value::Scope;
use arb::venues::binance::{Binance, ctx::Ctx, exec_rules, price_band, sell_band, symbols::Symbols, symbols_parse};
use arb::venues::market_cap::Top;
use limits_662_common::*;
use serde_json::{Value, json};

async fn env(test: &str) -> lost::Env {
    lost::env(test, "binance", &[("binance.api_key", "k"), ("binance.api_secret", "s")], &binance_settings()).await
}

fn ctx(e: &lost::Env) -> Ctx {
    crate::ctx_619!(binance, e, taps)
}

/// Ответ executionRules: FAR — вниз от референсной цены не больше 10 %, вверх 20 %; ETH — без нижней границы продажи.
fn rules() -> Value {
    json!({"symbolRules": [
        {"symbol": FAR, "rules": [{"ruleType": "PRICE_RANGE", "bidLimitMultUp": "1.2", "bidLimitMultDown": "0.8",
                                   "askLimitMultUp": "1.2", "askLimitMultDown": "0.9"}]},
        {"symbol": "ETHUSDT", "rules": [{"ruleType": "PRICE_RANGE", "askLimitMultUp": "1.1"}]},
        {"symbol": "BTCUSDT", "rules": []},
        {"symbol": "BNBUSDT", "rules": [{"ruleType": "OTHER", "askLimitMultDown": "0.5"}]}
    ]})
}

/// Справочник с парой FAR, у которой есть фильтр PERCENT_PRICE_BY_SIDE (продажа не ниже 0,2 опорной).
fn far_symbols() -> Symbols {
    let filter = json!({"filterType": "PERCENT_PRICE_BY_SIDE", "bidMultiplierUp": "5", "bidMultiplierDown": "0.2",
                        "askMultiplierUp": "5", "askMultiplierDown": "0.2", "avgPriceMins": 5});
    let s = Symbols::default();
    let spot = HashSet::from(["SPOT".to_string()]);
    s.load(symbols_parse::parse_list(&far_info(vec![filter]), "USDT", &spot).unwrap(), chrono::Utc::now());
    s
}

#[test]
fn execution_rules_are_parsed_by_side() {
    let map = exec_rules::parse(&rules()).unwrap();
    assert_eq!(map.len(), 2, "пары без PRICE_RANGE не попадают");
    let r = &map[FAR];
    assert_eq!((r.buy_up, r.buy_down, r.sell_up, r.sell_down), (Some(d("1.2")), Some(d("0.8")), Some(d("1.2")), Some(d("0.9"))));
    assert_eq!((map["ETHUSDT"].sell_up, map["ETHUSDT"].sell_down), (Some(d("1.1")), None), "нет множителя — нет границы");
    assert!(exec_rules::parse(&json!({})).is_err());
}

#[tokio::test]
async fn failed_refresh_keeps_pairs_and_old_rules_until_the_deadline() {
    let e = env("exec").await;
    let (c, s) = (ctx(&e), far_symbols());
    let path = "GET /api/v3/executionRules";
    e.srv.on(path, Some((200, rules())));
    assert!(s.exec.due(Duration::from_secs(60)), "правил ещё нет");
    assert_eq!(s.exec.refresh(&c).await.unwrap(), 2);
    assert!(!s.exec.due(Duration::from_secs(60)) && s.exec.due(Duration::ZERO));
    assert!(s.exec.get(&c, FAR).is_none(), "срок venue.symbols_stale_s не задан — правилу не верим");
    let at = Scope::Venue("binance".into());
    e.settings.set("venue.symbols_stale_s", at, Some(json!(60)), "тест").await.unwrap();
    e.srv.on(path, Some((500, json!({}))));
    assert!(s.exec.refresh(&c).await.is_err());
    assert_eq!(s.exec.get(&c, FAR).unwrap().sell_down, Some(d("0.9")), "прежнее правило живо");
    assert!(s.state(&arb::core::types::Pair::for_test_coin("FAR")).is_some(), "справочник пар цел");
    // Возраст — от начала запроса: правило, запрошенное 61 с назад, старше срока.
    let old = Instant::now().checked_sub(Duration::from_secs(61)).unwrap();
    s.exec.load(exec_rules::parse(&rules()).unwrap(), old);
    assert!(s.exec.get(&c, FAR).is_none() && s.exec.due(Duration::from_secs(60)));
}

/// Фон подписки читает правила сам, а их сбой подписке не мешает.
#[tokio::test]
async fn background_reads_the_rules_after_a_subscription() {
    let e = env("watch").await;
    binance_routes(&e, far_info(vec![]), "0");
    e.srv.on("GET /api/v3/executionRules", Some((500, json!({}))));
    let v: Arc<dyn Venue> = Arc::new(Binance::new(ctx(&e)));
    with_fees(&v, "FAR").await;
    for _ in 0..500 {
        if e.srv.hits("GET /api/v3/executionRules") > 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(e.srv.hits("GET /api/v3/executionRules"), 1);
    assert_eq!(e.srv.hits("GET /api/v3/exchangeInfo"), 1, "справочник пар лишний раз не читается");
}

#[tokio::test]
async fn button_is_stopped_only_when_the_best_buyer_is_outside_the_range() {
    let e = env("button").await;
    let (c, s) = (ctx(&e), far_symbols());
    let at = Scope::Venue("binance".into());
    e.settings.set("venue.symbols_stale_s", at, Some(json!(60)), "тест").await.unwrap();
    e.srv.on("GET /api/v3/referencePrice?", Some((200, json!({"symbol": FAR, "referencePrice": "1", "timestamp": 1}))));
    e.srv.on("GET /api/v3/avgPrice?", Some((200, json!({"mins": 5, "price": "2", "closeTime": 1}))));
    let top = |bid: &str| Top { bid: Some(d(bid)), ask: None };
    let read = async |bid: &str| {
        let b = sell_band::read(&c, &s, &arb::core::types::Pair::for_test_coin("FAR"), top(bid)).await.unwrap().unwrap();
        (b.limit_min, b.market_min)
    };
    // Правил ещё нет — границы прежние: только фильтр, 0,2 × 1.
    assert_eq!(read("0.5").await, (Some(d("0.2")), None));
    s.exec.load(exec_rules::parse(&rules()).unwrap(), Instant::now());
    assert_eq!(read("0.95").await, (Some(d("0.2")), Some(d("0.9"))), "покупатель в диапазоне — кнопка не остановлена");
    assert_eq!(read("0.85").await, (Some(d("0.9")), Some(d("0.9"))), "вне диапазона — не исполнится ничего");
    assert_eq!(e.srv.hits("GET /api/v3/executionRules"), 0, "нажатие правил не запрашивает");
    // Референсной цены нет — правило не действует, фильтр считается от средней: 0,2 × 2.
    e.srv.on("GET /api/v3/referencePrice?", Some((200, json!({"symbol": FAR, "referencePrice": null, "timestamp": 1}))));
    assert_eq!(read("0.85").await, (Some(d("0.4")), None));
    assert_eq!(price_band::read(&c, &s, &arb::core::types::Pair::for_test_coin("FAR"), Some(d("0.85"))).await.unwrap().unwrap().sell_min, Some(d("0.4")));
}
