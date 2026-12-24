//! Файл: tests/own_order_619.rs
//! Что проверяет: решение 619 (К1) — ответ на ордер потерян у Binance, HTX, Poloniex, Phemex, Kraken: ошибка «итог
//! неизвестен» несёт «чем найти»; свой ордер найден — его итог; чужой (другой свой ID, пара, сторона, количество, раньше
//! отправки) — человек (NotApplicable) и ни одной отмены; не найден — никогда не «не поставлен».
//! Настоящий транспорт адаптеров и локальный сервер; вид ответов — из документации бирж, числа — параметры теста.
//! Кто вызывает: cargo test. От чего зависит: tests/common/{lost_reply_619, venue_orders_619}.rs, arb::gateway.

#[path = "common/lost_reply_619.rs"]
mod lost;
#[path = "common/venue_orders_619.rs"]
mod orders;

use arb::core::types::TradeStatus;
use arb::gateway::errors::ErrorCode;
use arb::gateway::pending::PendingRef;
use orders::{CLIENT, Order, call, dec, known, own, symbol};
use serde_json::{Value, json};

const VENUES: [&str; 5] = ["binance", "htx", "poloniex", "phemex", "kraken"];

/// Биржа ордера не знает; постановка рвёт соединение. Возвращает: окружение и «чем найти» из ошибки.
async fn sent(test: &str, venue: &str) -> (lost::Env, PendingRef) {
    let (key, secret): (&'static str, &'static str) = match venue {
        "binance" => ("binance.api_key", "binance.api_secret"),
        "htx" => ("htx.api_key", "htx.api_secret"),
        "poloniex" => ("poloniex.api_key", "poloniex.api_secret"),
        "phemex" => ("phemex.api_key", "phemex.api_secret"),
        _ => ("kraken.api_key", "kraken.api_secret"),
    };
    let extra: &[(&'static str, Value)] = match venue {
        "binance" => &[("venue.recv_window_ms", json!(5000)), ("venue.my_trades_limit", json!(1000))],
        "phemex" => &[("venue.recv_window_ms", json!(5000))],
        _ => &[],
    };
    let e = lost::env(test, venue, &[(key, "k"), (secret, "c2VjcmV0")], extra).await;
    let (place, find, status, absent) = match venue {
        "binance" => ("POST /api/v3/order", "GET /api/v3/order?", 400, json!({ "code": -2013, "msg": "Order does not exist." })),
        "htx" => (
            "POST /v1/order/orders/place",
            "GET /v1/order/orders/getClientOrder?",
            200,
            json!({ "status": "error", "err-code": "base-record-invalid", "err-msg": "record invalid" }),
        ),
        "poloniex" => ("POST /orders", "GET /orders/cid:", 400, json!({ "code": 24101, "message": "Order not found" })),
        "phemex" => ("PUT /spot/orders/create", "GET /api-data/spots/orders/by-order-id?", 200, json!({ "code": 0, "data": [] })),
        _ => ("POST /0/private/AddOrder", "POST /0/private/ClosedOrders", 200, json!({ "error": [], "result": { "closed": {} } })),
    };
    e.srv.on("POST /0/private/OpenOrders", Some((200, json!({ "error": [], "result": { "open": {} } }))));
    e.srv.on(find, Some((status, absent)));
    e.srv.on(place, None);
    let err = call(venue, &e, None).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::OutcomeUnknown, "{venue}: {}", err.message);
    assert_eq!(e.srv.hits(place), 1, "{venue}: ордер ставится один раз");
    let p = *err.pending.unwrap_or_else(|| panic!("{venue}: нет «чем найти»"));
    assert_eq!((p.key().as_str(), p.symbol.as_deref(), p.sent_qty), (CLIENT, Some(symbol(venue)), Some(dec("2"))), "{venue}");
    (e, p)
}

fn cancels(e: &lost::Env) -> usize {
    ["DELETE ", "POST /v1/order/orders/submitCancelClientOrder", "POST /v1/order/orders/77/submitcancel", "POST /0/private/CancelOrder"]
        .iter()
        .map(|p| e.srv.hits(p))
        .sum()
}

#[tokio::test]
async fn own_order_with_lost_reply_is_found_by_the_bot() {
    for v in VENUES {
        let (e, p) = sent("own", v).await;
        known(v, &e, &own(v));
        let r = call(v, &e, Some(&p)).await.unwrap_or_else(|x| panic!("{v}: {}", x.message)).expect(v);
        assert_eq!((r.status, r.filled_qty, r.avg_price), (TradeStatus::Filled, dec("2"), dec("9")), "{v}");
        let fee = if v == "kraken" { "USDT" } else { "XBT" };
        assert_eq!(r.fees.iter().map(|f| (f.asset.as_str(), f.amount)).collect::<Vec<_>>(), [(fee, dec("0.01"))], "{v}");
        assert_eq!(r.venue_ref, "77", "{v}");
    }
}

#[tokio::test]
async fn foreign_order_goes_to_a_human_and_is_never_cancelled() {
    for v in VENUES {
        let (e, p) = sent("foreign", v).await;
        let (o, before) = (own(v), cancels(&e));
        let foreign = [
            Order { client: "a000000000zzz", ..o.clone() },
            Order { symbol: "ETHUSDT".into(), ..o.clone() },
            Order { side: "sell", ..o.clone() },
            Order { qty: "3", ..o.clone() },
            Order { ms: o.ms - 600_000, ..o.clone() },
        ];
        for (i, f) in foreign.iter().enumerate() {
            // У Phemex в ответе своего ID нет (сверяет фильтр биржи), у Kraken запись с другим ID не выбирается.
            if i == 0 && matches!(v, "phemex" | "kraken") {
                continue;
            }
            known(v, &e, f);
            let err = call(v, &e, Some(&p)).await.unwrap_err();
            assert_eq!(err.code, ErrorCode::NotApplicable, "{v} №{i}: {}", err.message);
        }
        assert_eq!(cancels(&e), before, "{v}: чужой ордер не отменяется");
    }
}

#[tokio::test]
async fn absent_order_is_never_reported_as_not_placed() {
    for v in VENUES {
        let (e, p) = sent("absent", v).await;
        match call(v, &e, Some(&p)).await {
            Ok(r) => assert!(r.is_none(), "{v}"),
            Err(x) => assert!(
                !matches!(x.code, ErrorCode::OrderRejected | ErrorCode::PriceOutOfRange | ErrorCode::SwapReverted | ErrorCode::NotApplicable),
                "{v}: {:?} {}",
                x.code,
                x.message
            ),
        }
    }
}
