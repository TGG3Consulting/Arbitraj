//! Файл: tests/multicur_order_ask_limit_770.rs
//! Что проверяет: решение 770, П6.2 — вопрос «есть ли ордер обмена» (Venue::find_order), на который биржа ответила HTTP 429 с телом «ордера нет»: это лимит, а не ответ.
//! Ответ 429 ставит паузу биржи на весь процесс, поэтому этот тест — отдельная программа, он в ней один, и до него ответов 429 у биржи не было.
//! Ответы составлены по документации.
//! Кто вызывает: cargo test. От чего зависит: tests/{band_688_common, cex_public_common, multicur_pairs_common}, common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod band_688_common;
mod cex_public_common;
mod multicur_pairs_common;

use arb::gateway::errors::ErrorCode;
use arb::gateway::pending::PendingRef;
use multicur_pairs_common::{BASE, coin, shop, symbol};
use serde_json::{Value, json};

/// Запрос ордера по своему ID и тело «ордера нет».
fn absent(v: &str) -> (&'static str, Value) {
    match v {
        "binance" => ("GET /api/v3/order?", json!({"code": -2013, "msg": "Order does not exist."})),
        "bybit" => ("GET /v5/order/realtime?", json!({"retCode": 0, "retMsg": "OK", "result": {"list": []}, "time": 1})),
        "htx" => ("GET /v1/order/orders/getClientOrder?", json!({"status": "error", "err-code": "base-record-invalid", "err-msg": "record invalid", "data": null})),
        "okx" => ("GET /api/v5/trade/order?", json!({"code": "51603", "msg": "Order does not exist", "data": []})),
        "bitget" => ("GET /api/v2/spot/trade/orderInfo?", json!({"code": "43001", "msg": "The order does not exist", "data": null})),
        "poloniex" => ("GET /orders/cid:", json!({"code": 21301, "message": "Order not found"})),
        _ => unreachable!("{v}"),
    }
}

#[tokio::test]
async fn limit_is_not_an_answer() {
    for v in ["binance", "bybit", "htx", "okx", "bitget", "poloniex"] {
        let s = shop("ask-limit", v).await;
        let (path, body) = absent(v);
        s.e.srv.on(path, Some((429, body)));
        let saved = PendingRef::order(&symbol(v, coin(v), "USDT"), "b123456789d770", 100.into(), &BASE);
        let got = s.x.find_order(&saved, chrono::Utc::now()).await;
        assert_eq!(s.e.srv.hits(path), 1, "{v}: вопрос дошёл до биржи");
        assert_eq!(got.unwrap_err().code, ErrorCode::RateLimited, "{v}");
    }
    // Отдельный вопрос бирж, у которых «ордера нет» ничего не доказывает (Venue::own_order): лимит — спросить позже, а не слова биржи.
    for v in ["gate", "kucoin", "mexc", "xt"] {
        let s = shop("own-limit", v).await;
        let (path, id, body) = match v {
            "gate" => ("GET /spot/orders/t-", "t-b123456789d770", json!({"label": "ORDER_NOT_FOUND", "message": "Order not found"})),
            "kucoin" => ("GET /api/v1/hf/orders/client-order/", "b123456789d770", json!({"code": "987654", "msg": "no order"})),
            "mexc" => ("GET /api/v3/order?", "b123456789d770", json!({"code": -2011, "msg": "Unknown order sent."})),
            _ => ("GET /v4/order?", "b123456789d770", json!({"rc": 1, "mc": "ORDER_005", "ma": [], "result": null})),
        };
        s.e.srv.on(path, Some((429, body)));
        let saved = PendingRef { sent_at_s: Some(chrono::Utc::now().timestamp()), ..PendingRef::order(&symbol(v, coin(v), "USDT"), id, 100.into(), &BASE) };
        let got = s.x.own_order(&saved).await;
        assert_eq!(s.e.srv.hits(path), 1, "{v}: вопрос дошёл до биржи");
        assert!(got.is_err(), "{v}: {got:?}");
    }
}
