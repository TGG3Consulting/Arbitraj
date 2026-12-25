//! Файл: tests/limits_binance_662.rs
//! Что проверяет: решение 662, Binance. ВСЕ ОТВЕТЫ СОСТАВЛЕНЫ ПО ФОРМАТУ официальной документации (rest-api.md, enums.md,
//! filters.md, faqs/price_range_execution_rules.md) — живых записей нет:
//! - продажа истекла по правилу PRICE_RANGE без исполнения — «не исполнился» с причиной; тексты LIMIT и MARKET разные; часть
//!   исполнена — частичный итог; покупка — как раньше; выяснение исхода — итог, а не ошибка;
//! - на живом ядре: LIMIT снят по PRICE_RANGE — рыночного ордера нет; LIMIT отклонён по PERCENT_PRICE, MARKET снят по
//!   PRICE_RANGE — рыночный ровно один, дальше человек;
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

use arb::core::deal::Step;
use arb::core::types::{Side, TradeResult, TradeStatus};
use arb::gateway::contract::Venue;
use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::gateway::pending::PendingRef;
use arb::settings::value::Scope;
use arb::venues::binance::{Binance, ctx::Ctx, exec_rules, order_rules::Prepared, price_band, resolve, sell_band, symbols::Symbols, symbols_parse, trade};
use arb::venues::market_cap::Top;
use limits_662_common::*;
use serde_json::{Value, json};

const RANGE: &str = "EXECUTION_RULE_PRICE_RANGE_EXCEEDED";
const PLACE: &str = "POST /api/v3/order?";
const KEYS: [(&str, &str); 2] = [("binance.api_key", "k"), ("binance.api_secret", "s")];

async fn env(test: &str) -> lost::Env {
    lost::env(test, "binance", &KEYS, &binance_settings()).await
}

fn ctx(e: &lost::Env) -> Ctx {
    crate::ctx_619!(binance, e, taps)
}

/// Ордер на 100 FAR с ответом reply — настоящей постановкой адаптера.
async fn place(e: &lost::Env, side: Side, kind: &str, reply: Value) -> GatewayResult<TradeResult> {
    e.srv.on(PLACE, Some((200, reply)));
    let p = Prepared {
        symbol: FAR.into(),
        qty: d("100"),
        price: d("0.5"),
        client_id: "s1".into(),
        params: vec![("symbol", FAR.into()), ("type", kind.into())],
    };
    trade::trade(&ctx(e), &Default::default(), req("binance", "FAR", side, "100", "0.5"), Some(p)).await
}

#[tokio::test]
async fn price_range_without_fill_is_not_filled_with_the_reason() {
    let e = env("cut").await;
    let r = place(&e, Side::Sell, "LIMIT", far_order("LIMIT", "100", "0", RANGE)).await.unwrap_err();
    assert_eq!(r.code, ErrorCode::OrderNotFilled);
    assert!(r.message.contains(RANGE) && r.message.contains("рыночный ордер под то же правило не отправляем"), "{}", r.message);
    assert!(r.raw.is_some() && r.pending.is_none(), "ответ приложен, искать нечего");
    // О-2: рыночный ордер уже отправлен — его текст этого не отрицает.
    let r = place(&e, Side::Sell, "MARKET", far_order("MARKET", "100", "0", RANGE)).await.unwrap_err();
    assert_eq!(r.code, ErrorCode::OrderNotFilled);
    assert!(r.message.contains("рыночный ордер 77 истёк") && !r.message.contains("не отправляем"), "{}", r.message);
    assert_eq!(e.srv.hits("GET "), 0, "ответ окончательный — ни одного лишнего запроса");
}

#[tokio::test]
async fn partial_fill_other_reason_and_buy_stay_as_before() {
    let e = env("same").await;
    let r = place(&e, Side::Sell, "LIMIT", far_order("LIMIT", "100", "40", RANGE)).await.unwrap();
    assert_eq!((r.status, r.filled_qty, r.avg_price), (TradeStatus::PartiallyFilled, d("40"), d("0.5")));
    let other = far_order("LIMIT", "100", "0", "UNFILLED_IOC_QUANTITY_EXPIRED");
    assert_eq!(place(&e, Side::Sell, "LIMIT", other).await.unwrap().status, TradeStatus::NotFilled);
    let buy = place(&e, Side::Buy, "LIMIT", far_order("LIMIT", "100", "0", RANGE)).await.unwrap();
    assert_eq!(buy.status, TradeStatus::NotFilled);
}

/// Ответ на ордер потерян, ордер найден по своему ID: снят по PRICE_RANGE — окончательный итог «не исполнился».
#[tokio::test]
async fn lost_reply_resolves_to_a_final_result() {
    let e = env("lost").await;
    let mut found = far_order("LIMIT", "100", "0", RANGE);
    found["time"] = json!(chrono::Utc::now().timestamp_millis());
    e.srv.on("GET /api/v3/order?", Some((200, found)));
    let ask = PendingRef { sent_at_s: Some(chrono::Utc::now().timestamp()), ..PendingRef::order(FAR, "s1", d("100")) };
    let r = resolve::trade(&ctx(&e), req("binance", "FAR", Side::Sell, "100", "0.5"), &ask).await.unwrap().unwrap();
    assert_eq!(r.status, TradeStatus::NotFilled);
}

/// Ядро с Binance: 1000 FAR на счёте, рыночная продажа после отказа по цене включена.
async fn stand(test: &str) -> (lost::Env, arb::core::Core) {
    let e = env(test).await;
    binance_routes(&e, far_info(vec![]), "1000");
    let on = arb::core::sell_range::ON;
    e.settings.set(on, Scope::Global, Some(json!(true)), "тест").await.unwrap();
    let v: Arc<dyn Venue> = Arc::new(Binance::new(ctx(&e)));
    with_fees(&v, "FAR").await;
    let c = core(&e, v).await;
    (e, c)
}

fn sent(e: &lost::Env, kind: &str) -> usize {
    e.srv.all(PLACE).iter().filter(|l| l.contains(&format!("type={kind}&"))).count()
}

#[test]
fn limit_cut_by_price_range_sends_no_market_order() {
    big(async {
        let (e, c) = stand("core-limit").await;
        e.srv.on(PLACE, Some((200, far_order("LIMIT", "1000", "0", RANGE))));
        arb::core::sell::sell_or_stuck(&c, deal("d1", "binance", "FAR", "1000", "0")).await;
        let (x, t) = saved(&c, "d1");
        assert_eq!((sent(&e, "LIMIT"), sent(&e, "MARKET")), (1, 0), "{t}");
        assert!(x.range_market().is_empty(), "отметка рыночного ордера не тратится");
        assert!(t.contains(RANGE), "{t}");
        assert_eq!((x.qty, x.step), (d("1000"), Step::WaitingHuman), "{t}");
    });
}

#[test]
fn percent_price_then_market_cut_is_one_market_order_and_a_human() {
    big(async {
        let (e, c) = stand("core-market").await;
        let refuse = json!({"code": -1013, "msg": "Filter failure: PERCENT_PRICE_BY_SIDE"});
        e.srv.on_has(PLACE, "type=LIMIT&", Some((400, refuse)));
        e.srv.on_has(PLACE, "type=MARKET&", Some((200, far_order("MARKET", "1000", "0", RANGE))));
        arb::core::sell::sell_or_stuck(&c, deal("d2", "binance", "FAR", "1000", "0")).await;
        let (x, t) = saved(&c, "d2");
        assert_eq!(sent(&e, "MARKET"), 1, "{t}");
        assert!(t.contains("рыночный ордер 77 истёк") && !t.contains("не отправляем"), "{t}");
        assert_eq!((x.qty, x.step), (d("1000"), Step::WaitingHuman), "{t}");
    });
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
    assert!(s.state("FAR").is_some(), "справочник пар цел");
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
        let b = sell_band::read(&c, &s, "FAR", top(bid)).await.unwrap().unwrap();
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
    assert_eq!(price_band::read(&c, &s, "FAR").await.unwrap().unwrap().sell_min, Some(d("0.4")));
}
