//! Файл: tests/limits_entry_662.rs
//! Что проверяет: решение 662 — множители правила исполнения Binance PRICE_RANGE в предпроверке сделки (контракт price_band):
//! покупка на Binance — обе границы от референсной цены; продажа — только нижняя, от меньшей из референсной и лучшего
//! покупателя: резкий рост сделку не закрывает, мусорный хвост отсекается. Какой объём пропустит ядро — его же
//! core/price_band.rs check. Передача покупателя из стакана — limits_entry_live_662.rs.
//! ВСЕ ОТВЕТЫ СОСТАВЛЕНЫ ПО ФОРМАТУ официальной документации (rest-api.md: exchangeInfo, executionRules, referencePrice, avgPrice).
//!
//! Кто вызывает: cargo test. От чего зависит: tests/limits_662_common, tests/common/lost_reply_619.rs, arb::venues::binance.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod limits_662_common;

use std::collections::HashSet;
use std::time::Instant;

use arb::core::price_band::check;
use arb::core::size::Fail;
use arb::core::types::Side;
use arb::gateway::price_band::{PriceBand, PriceBandRule};
use arb::settings::value::Scope;
use arb::venues::binance::{exec_rules, price_band, symbols::Symbols, symbols_parse};
use limits_662_common::*;
use rust_decimal::Decimal;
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
    let (s, bid) = (symbols(true), Some(d("1")));
    // Правил нет — границы только фильтра, как раньше.
    let b = price_band::read(&c, &s, &arb::core::types::Pair::for_test_coin("FAR"), bid).await.unwrap().unwrap();
    assert_eq!(sides(&b), want(["5", "0.2", "5", "0.2"]));
    assert!(!b.note.contains("PRICE_RANGE"), "{}", b.note);
    s.exec.load(exec_rules::parse(&rules()).unwrap(), Instant::now());
    let before = e.srv.hits("GET ");
    let b = price_band::read(&c, &s, &arb::core::types::Pair::for_test_coin("FAR"), bid).await.unwrap().unwrap();
    assert_eq!(sides(&b), want(["1.2", "0.8", "5", "0.9"]), "верх продажи — только фильтр");
    assert!(b.note.contains("PRICE_RANGE"), "{}", b.note);
    assert_eq!(e.srv.hits("GET ") - before, 2, "те же два запроса: референсная и средняя");
    // Референсной цены нет: фильтр — от средней 2, правило на среднюю не переходит.
    e.srv.on(reference, Some((200, json!({"symbol": FAR, "referencePrice": null, "timestamp": 1}))));
    let b = price_band::read(&c, &s, &arb::core::types::Pair::for_test_coin("FAR"), bid).await.unwrap().unwrap();
    assert_eq!(sides(&b), want(["10", "0.4", "10", "0.4"]));
    // Пара только с PRICE_RANGE — ни запроса, ни границы, как раньше.
    let only = symbols(false);
    only.exec.load(exec_rules::parse(&rules()).unwrap(), Instant::now());
    let before = e.srv.hits("GET ");
    assert!(price_band::read(&c, &only, &arb::core::types::Pair::for_test_coin("FAR"), bid).await.unwrap().is_none());
    assert_eq!(e.srv.hits("GET "), before);
}

/// Границы фильтра продажи и покупки (числа условные).
fn filter(min: &str, max: &str) -> PriceBand {
    let (lo, hi) = (Some(d(min)), Some(d(max)));
    PriceBand { buy_max: hi, buy_min: lo, sell_max: hi, sell_min: lo, note: String::new() }
}

/// Правило исполнения: 0,9 и 1,1 с каждой стороны (числа условные).
fn rule() -> PriceBandRule {
    let (up, down) = (Some(d("1.1")), Some(d("0.9")));
    PriceBandRule { buy_up: up, buy_down: down, sell_up: up, sell_down: down, ..PriceBandRule::default() }
}

/// Уровень покупателя: цена, количество.
type Level = (&'static str, i64);

/// Случай: название, референсная цена, покупатели, объём входа.
type Case = (&'static str, &'static str, &'static [Level], i64);

/// Наибольший объём продажи по стакану, который пропустит ядро: худшая цена плана внутри коридора. 0 — сделки нет.
fn enters(bids: &[Level], band: &PriceBand) -> Decimal {
    for k in (1..=bids.len()).rev() {
        match check("binance", Some(band), Side::Sell, d(bids[k - 1].0)) {
            Ok(()) => return bids[..k].iter().map(|b| Decimal::from(b.1)).sum(),
            Err(Fail::TooLarge(_)) => {}
            Err(_) => return Decimal::ZERO,
        }
    }
    Decimal::ZERO
}

/// Проверка механизма: рост и падение вход не закрывают, хвост отсекается. «Объём» — сколько пустит предпроверка, а не сколько
/// продастся: на росте продажа пройдёт, только если предел биржи поднимется к приходу монеты.
#[test]
fn sharp_rise_enters_and_a_junk_tail_is_cut() {
    let cases: [Case; 9] = [
        ("спокойно", "1", &[("1", 500), ("0.99", 1000)], 1500),
        ("мусорный хвост", "1", &[("1", 500), ("0.85", 1000)], 500),
        ("рост — случай владельца", "1", &[("1.15", 1500)], 1500),
        ("рост и мелкий хвост", "1", &[("1.15", 500), ("0.95", 1000)], 1500),
        ("рост и мусорный хвост", "1", &[("1.15", 500), ("0.85", 1000)], 500),
        ("падение", "1", &[("0.85", 1500)], 1500),
        ("падение и хвост", "1", &[("0.85", 500), ("0.70", 1000)], 500),
        ("откат после роста", "1.15", &[("1", 1500)], 1500),
        // Известный минус: на падении верхний покупатель мал — годна одна монета, это меньше минимума биржи, сделки нет.
        ("падение с тонким верхом", "1", &[("0.95", 1), ("0.80", 1500)], 1),
    ];
    for (name, reference, bids, want) in cases {
        let b = price_band::with_range(filter("0.2", "5"), &rule(), d(reference), Some(d(bids[0].0)));
        assert_eq!(enters(bids, &b), Decimal::from(want), "{name}: {b:?}");
    }
    // Свежего стакана нет — нижней границы PRICE_RANGE у продажи нет, хвост режет только фильтр.
    let b = price_band::with_range(filter("0.2", "5"), &rule(), d("1"), None);
    assert_eq!(enters(&[("1", 500), ("0.85", 1000)], &b), d("1500"));
    assert!(b.note.contains("PRICE_RANGE у продажи не учтён: нет свежего стакана"), "{}", b.note);
}

/// Проверка механизма: фильтры PERCENT_PRICE* не ослабляются, покупка от лучшего покупателя не зависит.
#[test]
fn filters_and_the_buy_side_are_not_loosened() {
    let bid = |p: &str| Some(d(p));
    let tight = price_band::with_range(filter("0.2", "1.1"), &rule(), d("1"), bid("1.15"));
    assert_eq!(enters(&[("1.15", 1500)], &tight), Decimal::ZERO, "выше верхней границы фильтра — сделки нет, как раньше");
    let low = price_band::with_range(filter("0.95", "5"), &rule(), d("1"), bid("0.85"));
    assert_eq!(low.sell_min, bid("0.95"), "нижняя граница фильтра строже");
    for b in [bid("1.15"), bid("0.85"), None] {
        let x = price_band::with_range(filter("0.2", "5"), &rule(), d("1"), b);
        assert_eq!((x.buy_max, x.buy_min, x.sell_max), (bid("1.1"), bid("0.9"), bid("5")), "{b:?}");
    }
    let x = price_band::with_range(filter("0.2", "5"), &rule(), d("1"), bid("0.85"));
    assert_eq!(x.sell_min, bid("0.765"));
    assert!(x.note.contains("PRICE_RANGE: продажа — нижняя граница от цены 0.85"), "{}", x.note);
    let half = PriceBandRule { sell_down: None, ..rule() };
    let x = price_band::with_range(filter("0.2", "5"), &half, d("1"), bid("0.85"));
    assert_eq!(x.sell_min, bid("0.2"));
    assert!(x.note.contains("PRICE_RANGE у продажи не учтён: нет множителя"), "{}", x.note);
}
