//! Файл: tests/cut_686_common/mod.rs
//! Что делает: проверка механизма, составлено по документации — стенд решения 686: настоящие адаптеры Poloniex и CoinEx ходят
//! в локальный сервер (tests/common/lost_reply_619.rs). Живых ответов с кодами «уменьшите объём» нет: вид ответов — из
//! документации бирж (https://api-docs.poloniex.com/spot/api/private/order, https://docs.coinex.com/api/v2/spot/order/http/put-order),
//! числа — параметры теста. Пара FAR/USDT: шаг количества 0,1, минимум 1 монета.
//! Кто вызывает: tests/cut_size_686.rs, tests/cut_size_edges_686.rs, tests/core_cut_size_686.rs.
//! От чего зависит: arb::venues::{poloniex, coinex}, tests/common/lost_reply_619.rs.
#![allow(dead_code)]

use std::sync::Arc;

use arb::core::types::{Asset, Side, TradeRequest, VenueId};
use arb::gateway::contract::Venue;
use arb::settings::value::Scope;
use arb::venues::{coinex, poloniex};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use crate::lost::{self, Env};

pub const BOTH: [&str; 2] = ["poloniex", "coinex"];
/// Предел делений — существующая настройка.
pub const MAX: &str = "stuck.unsent_retries_max";
/// Отказ Poloniex дословно.
pub const POLO_TEXT: &str = "Order size would cause too much price movement. Reduce order size.";

pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Начало строки запроса постановки ордера.
pub fn place(v: &str) -> &'static str {
    if v == "poloniex" { "POST /orders " } else { "POST /v2/spot/order " }
}

/// Поле тела с количеством, как оно уходит на биржу.
pub fn has(v: &str, qty: &str) -> String {
    let field = if v == "poloniex" { "quantity" } else { "amount" };
    format!("\"{field}\":\"{qty}\"")
}

/// Ответ-отказ биржи с кодом.
pub fn refuse(v: &str, code: i64, msg: &str) -> Option<(u16, Value)> {
    Some(if v == "poloniex" {
        (400, json!({"code": code, "message": msg}))
    } else {
        (200, json!({"code": code, "data": {}, "message": msg}))
    })
}

/// Отказ «уменьшите объём».
pub fn too_big(v: &str) -> Option<(u16, Value)> {
    if v == "poloniex" {
        return refuse(v, 21356, POLO_TEXT);
    }
    refuse(v, 3627, "The current market depth is low, please reduce your order amount and try again.")
}

/// Ордер на `qty` принят (id — само количество) и исполнен на `filled` по 0,5.
pub fn fills(e: &Env, v: &str, qty: &str, filled: &str) {
    let sum = (d(filled) * d("0.5")).to_string();
    let none = d(filled).is_zero();
    if v == "poloniex" {
        let state = if none { "CANCELED" } else if filled == qty { "FILLED" } else { "PARTIALLY_CANCELED" };
        e.srv.on_has(place(v), &has(v, qty), Some((200, json!({"id": qty, "clientOrderId": "c"}))));
        let order = json!({"id": qty, "symbol": "FAR_USDT", "side": "SELL", "state": state, "quantity": qty,
                           "filledQuantity": filled, "filledAmount": sum});
        e.srv.on(&format!("GET /orders/{qty} "), Some((200, order)));
        let deals = json!([{"quantity": filled, "feeAmount": "0.1", "feeCurrency": "USDT"}]);
        e.srv.on(&format!("GET /orders/{qty}/trades"), Some((200, deals)));
        return;
    }
    let state = if none { "canceled" } else if filled == qty { "filled" } else { "part_canceled" };
    let data = json!({"order_id": qty, "status": state, "filled_amount": filled, "filled_value": sum,
                      "base_fee": "0", "quote_fee": "0.1", "discount_fee": "0"});
    let ok = json!({"code": 0, "data": data, "message": "OK"});
    e.srv.on_has(place(v), &has(v, qty), Some((200, ok.clone())));
    e.srv.on_has("GET /v2/spot/order-status?", &format!("order_id={qty} "), Some((200, ok)));
}

/// Окружение биржи: справочник пар; tif — срок ордера; max — предел делений (None — не задан).
pub async fn env(test: &str, v: &'static str, tif: &str, max: Option<u64>) -> Env {
    let keys: [(&'static str, &str); 2] = if v == "poloniex" {
        [("poloniex.api_key", "k"), ("poloniex.api_secret", "s")]
    } else {
        [("coinex.api_key", "k"), ("coinex.api_secret", "s")]
    };
    let tif = if v == "poloniex" { tif.to_uppercase() } else { tif.to_string() };
    let set = [("venue.order_time_in_force", json!(tif)), ("venue.my_trades_limit", json!(100))];
    let e = lost::env(&format!("686-{test}"), v, &keys, &set).await;
    if let Some(n) = max {
        e.settings.set(MAX, Scope::Global, Some(json!(n)), "тест").await.unwrap();
    }
    if v == "poloniex" {
        let lim = json!({"priceScale": 4, "quantityScale": 1, "minQuantity": "1", "minAmount": "0.1",
                         "maxQuantity": "0", "maxAmount": "0", "highestBid": "0", "lowestAsk": "0"});
        let pair = json!([{"symbol": "FAR_USDT", "baseCurrencyName": "FAR", "quoteCurrencyName": "USDT", "state": "NORMAL",
                           "symbolTradeLimit": lim}]);
        e.srv.on("GET /markets ", Some((200, pair)));
    } else {
        let pair = json!([{"market": "FARUSDT", "base_ccy": "FAR", "quote_ccy": "USDT", "base_ccy_precision": 1,
                           "quote_ccy_precision": 4, "min_amount": "1", "status": "online",
                           "is_api_trading_available": true}]);
        e.srv.on("GET /v2/spot/market", Some((200, json!({"code": 0, "data": pair, "message": "OK"}))));
    }
    e
}

/// Настоящий адаптер биржи.
pub fn venue(e: &Env, v: &str) -> Arc<dyn Venue> {
    if v == "poloniex" {
        return Arc::new(poloniex::Poloniex::new(crate::ctx_619!(poloniex, e)));
    }
    Arc::new(coinex::CoinEx::new(crate::ctx_619!(coinex, e)))
}

/// Запрос ядра: FAR по худшей цене 0,5.
pub fn ask(v: &str, side: Side, qty: &str) -> TradeRequest {
    TradeRequest {
        venue: VenueId(v.into()),
        asset: Asset { chain: None, ticker: "FAR".into(), contract: None },
        side,
        qty: d(qty),
        worst_price: arb::core::types::OwnPx::for_test(d("0.5")),
        deal_id: "d686".into(),
        route: None,
        exit_position: side == Side::Sell,
        remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    }
}

/// Тела всех поставленных ордеров по порядку.
pub fn bodies(e: &Env, v: &str) -> Vec<Value> {
    let body = |l: String| serde_json::from_str(&l[l.find('{').unwrap()..]).unwrap();
    e.srv.all(place(v)).into_iter().map(body).collect()
}

/// Количества поставленных ордеров по порядку.
pub fn sent(e: &Env, v: &str) -> Vec<String> {
    let field = if v == "poloniex" { "quantity" } else { "amount" };
    bodies(e, v).iter().map(|b| b[field].as_str().unwrap().to_string()).collect()
}

/// Свой ID ордера в теле.
pub fn own_id(v: &str, body: &Value) -> String {
    let field = if v == "poloniex" { "clientOrderId" } else { "client_id" };
    body[field].as_str().unwrap().to_string()
}

/// Строки журнала о делении.
pub async fn notes(e: &Env) -> Vec<String> {
    let all = e.journal.list(1000, None).await.unwrap();
    let cut = all.into_iter().filter(|r| r.kind == "venue.order" && r.message.contains("решение 686"));
    cut.map(|r| r.message).collect()
}
