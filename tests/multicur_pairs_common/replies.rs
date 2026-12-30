//! Файл: tests/multicur_pairs_common/replies.rs
//! Что делает: ответы биржи на ордер в стенде решения 770: «принят», «исполнен», «найден по своему ID». Составлены по полям документации,
//! которые читают trade.rs, order_state.rs, fills.rs и resolve.rs каждой биржи (ссылки — там): запись ордера — приватная, в репозиторий
//! не кладётся. У пары к USDT и пары к USDC разные номер ордера, сумма, комиссия и её валюта: чужой ответ виден сразу.
//! Кто вызывает: tests/multicur_orders_770.rs. От чего зависит: tests/common/lost_reply_619.rs, tests/band_688_common.

use rust_decimal::Decimal;
use serde_json::{Value, json};

use super::{coin, symbol};
use crate::band_688_common as bench;
use crate::lost::Env;

/// Исполненный ордер пары: номер, сумма за 100 монет, комиссия.
pub struct Fact {
    pub id: &'static str,
    pub sum: &'static str,
    pub fee: &'static str,
}

pub fn fact(quote: &str) -> Fact {
    if quote == "USDC" { Fact { id: "77", sum: "151", fee: "0.302" } } else { Fact { id: "71", sum: "150", fee: "0.15" } }
}

/// Обёртка успешного ответа биржи.
fn ok(v: &str, data: Value) -> Value {
    match v {
        "kucoin" => json!({"code": "200000", "data": data}),
        "bitget" => json!({"code": "00000", "msg": "success", "data": data}),
        "okx" => json!({"code": "0", "msg": "", "data": data}),
        "bybit" => json!({"retCode": 0, "retMsg": "OK", "result": data, "time": 1}),
        "bingx" | "phemex" => json!({"code": 0, "msg": "", "data": data}),
        "htx" => json!({"status": "ok", "data": data}),
        "kraken" => json!({"error": [], "result": data}),
        "xt" => json!({"rc": 0, "mc": "SUCCESS", "ma": [], "result": data}),
        _ => data,
    }
}

/// Начало запроса состояния ордера.
fn state_path(v: &str) -> &'static str {
    match v {
        "kucoin" => "GET /api/v1/hf/orders/",
        "mexc" | "binance" => "GET /api/v3/order?",
        "gate" => "GET /spot/orders/",
        "bybit" => "GET /v5/order/realtime?",
        "bitget" => "GET /api/v2/spot/trade/orderInfo?",
        "okx" => "GET /api/v5/trade/order?",
        "htx" => "GET /v1/order/orders/",
        "kraken" => "POST /0/private/",
        "phemex" => "GET /api-data/spots/orders/by-order-id?",
        "poloniex" => "GET /orders/",
        "xt" => "GET /v4/order?",
        _ => "GET /openApi/spot/v1/trade/query",
    }
}

/// Продажа 100 монет исполнена целиком. client — свой ID ордера.
fn done(v: &str, quote: &str, client: &str) -> Value {
    let (c, f, s) = (coin(v), fact(quote), symbol(v, coin(v), quote));
    let avg = f.sum.parse::<Decimal>().unwrap() / Decimal::ONE_HUNDRED;
    let now = chrono::Utc::now().timestamp_millis();
    // Phemex шлёт числа целыми в масштабе 10^8.
    let e8 = |x: &str| bench::wire("phemex", x).parse::<i64>().unwrap();
    let o = match v {
        "kucoin" => json!({"id": f.id, "clientOid": client, "symbol": s, "side": "sell", "active": false, "size": "100", "dealSize": "100",
                           "dealFunds": f.sum, "fee": f.fee, "feeCurrency": quote}),
        "mexc" | "binance" => json!({"symbol": s, "orderId": f.id, "clientOrderId": client, "side": "SELL", "origQty": "100", "executedQty": "100",
                                     "cummulativeQuoteQty": f.sum, "status": "FILLED", "time": chrono::Utc::now().timestamp_millis()}),
        "gate" => json!({"id": f.id, "text": client, "currency_pair": s, "side": "sell", "status": "closed", "amount": "100", "filled_amount": "100",
                         "filled_total": f.sum, "fee": f.fee, "fee_currency": quote, "gt_fee": "0", "point_fee": "0"}),
        "bybit" => json!({"orderId": f.id, "orderLinkId": client, "symbol": s, "side": "Sell", "orderStatus": "Filled", "qty": "100",
                          "cumExecQty": "100", "cumExecValue": f.sum, "cumFeeDetail": {quote: f.fee}}),
        "bitget" => json!({"orderId": f.id, "clientOid": client, "symbol": s, "side": "sell", "status": "filled", "size": "100", "baseCoin": c,
                           "quoteCoin": quote, "baseVolume": "100", "quoteVolume": f.sum,
                           "feeDetail": json!({"newFees": {"c": 0, "d": 0, "deduction": false, "r": 0, "t": format!("-{}", f.fee)}}).to_string()}),
        "okx" => json!({"ordId": f.id, "clOrdId": client, "instId": s, "side": "sell", "state": "filled", "sz": "100", "accFillSz": "100",
                        "avgPx": avg.to_string(), "fee": format!("-{}", f.fee), "feeCcy": quote}),
        "htx" => json!({"id": f.id, "client-order-id": client, "symbol": s, "type": "sell-ioc", "state": "filled", "amount": "100",
                        "filled-amount": "100", "filled-cash-amount": f.sum, "created-at": now}),
        "kraken" => json!({"status": "closed", "descr": {"pair": s, "type": "sell"}, "vol": "100", "vol_exec": "100", "price": avg.to_string(),
                           "fee": f.fee, "cl_ord_id": client, "opentm": now / 1000}),
        "phemex" => json!({"orderID": f.id, "clOrdID": client, "symbol": s, "side": "Sell", "ordStatus": "Filled", "baseQtyEv": e8("100"),
                           "cumBaseValueEv": e8("100"), "cumQuoteValueEv": e8(f.sum), "feeCurrency": quote, "cumFeeEv": e8(f.fee),
                           "createTimeNs": now * 1_000_000}),
        "poloniex" => json!({"id": f.id, "clientOrderId": client, "symbol": s, "side": "SELL", "state": "FILLED", "quantity": "100",
                             "filledQuantity": "100", "filledAmount": f.sum, "createTime": now}),
        "xt" => json!({"orderId": f.id, "clientOrderId": client, "symbol": s, "side": "SELL", "state": "FILLED", "origQty": "100",
                       "executedQty": "100", "avgPrice": avg.to_string(), "tradeQuote": f.sum, "fee": f.fee, "feeCurrency": quote.to_lowercase()}),
        _ => json!({"orderId": f.id, "clientOrderID": client, "symbol": s, "side": "SELL", "origQty": "100", "executedQty": "100",
                    "cummulativeQuoteQty": f.sum, "status": "FILLED", "fee": format!("-{}", f.fee), "feeAsset": quote}),
    };
    match v {
        "bitget" | "okx" | "phemex" => json!([o]),
        "bybit" => json!({"list": [o]}),
        _ => o,
    }
}

/// Биржа знает исполненный ордер пары: состояние (по номеру или своему ID) и сделки.
pub fn known(e: &Env, v: &str, quote: &str, client: &str) {
    let (f, s) = (fact(quote), symbol(v, coin(v), quote));
    let on = |start: &str, has: &str, data: Value| e.srv.on_has(start, has, Some((200, ok(v, data))));
    match v {
        "kraken" => {
            on("POST /0/private/QueryOrders", &format!("txid={}", f.id), json!({f.id: done(v, quote, client)}));
            on("POST /0/private/OpenOrders", "", json!({"open": {}}));
            if !client.is_empty() {
                on("POST /0/private/ClosedOrders", client, json!({"closed": {f.id: done(v, quote, client)}}));
            }
            return;
        }
        "htx" | "poloniex" => {
            on(state_path(v), &format!("/orders/{}", f.id), done(v, quote, client));
            if !client.is_empty() {
                on(state_path(v), client, done(v, quote, client));
            }
            // Сделки ордера — по номеру; запрос длиннее запроса состояния, поэтому ответ ставится после него.
            if v == "htx" {
                let fill = json!([{"symbol": s, "filled-amount": "100", "filled-fees": f.fee, "fee-currency": quote.to_lowercase()}]);
                on(state_path(v), &format!("/orders/{}/matchresults", f.id), fill);
            } else {
                on(state_path(v), &format!("/orders/{}/trades", f.id), json!([{"quantity": "100", "feeAmount": f.fee, "feeCurrency": quote}]));
            }
            return;
        }
        _ => {}
    }
    // У Bybit и Bitget запрос состояния символа не несёт — только номер или свой ID.
    let keys = match v {
        "bybit" | "bitget" => vec![f.id.to_string(), client.to_string()],
        "xt" => vec![format!("orderId={}", f.id), client.to_string()],
        _ => vec![s.clone()],
    };
    for k in keys.iter().filter(|k| !k.is_empty()) {
        e.srv.on_has(state_path(v), k, Some((200, ok(v, done(v, quote, client)))));
    }
    if ["mexc", "binance"].contains(&v) {
        let fills = json!([{"symbol": s, "orderId": f.id, "qty": "100", "commission": f.fee, "commissionAsset": quote}]);
        e.srv.on_has("GET /api/v3/myTrades?", &s, Some((200, fills)));
    }
}

/// Биржа принимает и сразу исполняет продажу обеих пар.
pub fn accept(e: &Env, v: &str) {
    accept_in(e, v, &["USDT", "USDC"]);
}

/// То же для пар к этим валютам.
pub fn accept_in(e: &Env, v: &str, quotes: &[&str]) {
    for quote in quotes.iter().copied() {
        let id = fact(quote).id;
        let placed = match v {
            "okx" => json!([{"ordId": id, "clOrdId": "", "sCode": "0", "sMsg": ""}]),
            "gate" => json!({"id": id, "status": "open"}),
            "htx" => json!(id),
            "kraken" => json!({"descr": {"order": ""}, "txid": [id]}),
            "phemex" => json!({"orderID": id, "bizError": 0, "ordStatus": "New"}),
            "poloniex" => json!({"id": id, "clientOrderId": ""}),
            _ => json!({"orderId": id}),
        };
        e.srv.on_has(bench::case(v).place, &symbol(v, coin(v), quote), Some((200, ok(v, placed))));
        known(e, v, quote, "");
    }
}

/// Ответ на постановку ордера теряется: соединение рвётся после приёма запроса.
pub fn lose(e: &Env, v: &str) {
    e.srv.on(bench::case(v).place, None);
}
