//! Файл: tests/common/venue_orders_619.rs
//! Что делает: решение 619 — ордер одной и той же покупки у пяти бирж: отправка и вопрос «чем кончилось» настоящими
//! функциями адаптеров (call), ответы биржи «ордер исполнен» по полям её документации (known).
//! Кто вызывает: tests/own_order_619.rs. От чего зависит: arb::venues::{binance, htx, poloniex, phemex, kraken},
//! tests/common/lost_reply_619.rs.

use std::collections::HashMap;

use arb::core::types::{Asset, Side, TradeRequest, TradeResult, VenueId};
use arb::gateway::errors::GatewayResult;
use arb::gateway::pending::PendingRef;
use arb::venues::{binance, htx, kraken, phemex, poloniex};
use rust_decimal::Decimal;
use serde_json::json;

use crate::lost::Env;

/// Свой ID ордера в тестах.
pub const CLIENT: &str = "a123456789d619";

/// Число из текста.
pub fn dec(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Запрос ядра: покупка 2 XBT.
pub fn request(venue: &str) -> TradeRequest {
    TradeRequest {
        venue: VenueId(venue.into()),
        asset: Asset { chain: None, ticker: "XBT".into(), contract: None },
        side: Side::Buy,
        qty: dec("2"),
        worst_price: arb::core::types::OwnPx::for_test(dec("10")),
        deal_id: "d619".into(),
        route: None,
        exit_position: false,
        remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    }
}

/// Символ пары у площадки; у Kraken ключ AssetPairs длиннее имени в descr.pair (пример документации).
pub fn symbol(venue: &str) -> &'static str {
    match venue {
        "htx" => "xbtusdt",
        "poloniex" => "XBT_USDT",
        "phemex" => "sXBTUSDT",
        "kraken" => "XXBTZUSDT",
        _ => "XBTUSDT",
    }
}

/// Отправка (что: None) или вопрос «чем кончилось» (что: чем найти).
pub async fn call(venue: &str, e: &Env, ask: Option<&PendingRef>) -> GatewayResult<Option<TradeResult>> {
    let (req, symbol, client) = (request(venue), symbol(venue).to_string(), CLIENT.to_string());
    let (qty, price, received) = (req.qty, req.worst_price.get(), "XBT".to_string());
    match venue {
        "binance" => {
            let c = crate::ctx_619!(binance, e, taps);
            let Some(p) = ask else {
                let o = binance::order_rules::Prepared { symbol, qty, price, client_id: client, params: vec![] };
                return binance::trade::trade(&c, &Default::default(), req, Some(o)).await.map(Some);
            };
            binance::resolve::trade(&c, req, p).await
        }
        "htx" => {
            let c = crate::ctx_619!(htx, e);
            let Some(p) = ask else {
                let o = htx::order_rules::Prepared { symbol, qty, price, client_oid: client, received, body: json!({}) };
                return htx::trade::trade(&c, &Default::default(), &Default::default(), req, Some(o)).await.map(Some);
            };
            htx::resolve::trade(&c, req, p).await
        }
        "poloniex" => {
            let c = crate::ctx_619!(poloniex, e);
            let Some(p) = ask else {
                let o = poloniex::order_rules::Prepared { symbol, qty, price, client_id: client, received, body: json!({}) };
                return poloniex::trade::trade(&c, &Default::default(), req, Some(o)).await.map(Some);
            };
            poloniex::resolve::trade(&c, req, p).await
        }
        "phemex" => {
            let (c, s) = (crate::ctx_619!(phemex, e), phemex::symbols::Symbols::default());
            let scales = HashMap::from([("XBT".to_string(), 8)]);
            s.load(phemex::symbols_parse::Parsed { pairs: HashMap::new(), scales, skipped: vec![] }, chrono::Utc::now());
            let Some(p) = ask else {
                let (base_scale, quote_scale, query) = (8, 8, vec![]);
                let o = phemex::order_rules::Prepared { symbol, qty, price, cl_ord_id: client, received, base_scale, quote_scale, query };
                return phemex::trade::trade(&c, &s, req, Some(o)).await.map(Some);
            };
            phemex::resolve::trade(&c, &s, req, p).await
        }
        _ => {
            let (c, s) = (crate::ctx_619!(kraken, e, lane), kraken::symbols::Symbols::default());
            let one = Decimal::ONE;
            let rules = kraken::symbols::SymbolRules {
                symbol: symbol.clone(), wsname: "XBT/USDT".into(), tick_size: one, step_size: one, lot_decimals: 0, price_decimals: 0,
                min_qty: None, min_cost: None, status: 1, state: "online".into(),
            };
            s.load(HashMap::from([("XBT".to_string(), rules)]), chrono::Utc::now());
            let Some(p) = ask else {
                let o = kraken::order_rules::Prepared { symbol, qty, price, cl_ord_id: client, form: vec![] };
                return kraken::trade::trade(&c, &s, req, Some(o)).await.map(Some);
            };
            kraken::resolve::trade(&c, &s, req, p).await
        }
    }
}

/// Поля ордера, которые меняют тесты.
#[derive(Clone)]
pub struct Order {
    pub client: &'static str,
    pub symbol: String,
    pub side: &'static str,
    pub qty: &'static str,
    pub ms: i64,
}

/// Наш ордер, каким его вернула бы биржа.
pub fn own(venue: &str) -> Order {
    let symbol = if venue == "kraken" { "XBTUSDT" } else { symbol(venue) };
    Order { client: CLIENT, symbol: symbol.into(), side: "buy", qty: "2", ms: chrono::Utc::now().timestamp_millis() }
}

/// Биржа знает ордер: исполнен целиком на 18 USDT (вид — поля документации).
pub fn known(venue: &str, e: &Env, o: &Order) {
    let up = o.side.to_uppercase();
    let ev = |s: &str| (dec(s) * dec("100000000")).normalize().to_string();
    let (path, body, fees) = match venue {
        "binance" => (
            "GET /api/v3/order?",
            json!({ "symbol": o.symbol, "orderId": 77, "clientOrderId": o.client, "side": up, "origQty": o.qty, "executedQty": o.qty,
                "cummulativeQuoteQty": "18", "status": "FILLED", "time": o.ms }),
            Some(("GET /api/v3/myTrades?", json!([{ "orderId": 77, "qty": o.qty, "commission": "0.01", "commissionAsset": "XBT" }]))),
        ),
        "htx" => (
            "GET /v1/order/orders/getClientOrder?",
            json!({ "status": "ok", "data": { "id": 77, "client-order-id": o.client, "symbol": o.symbol, "type": format!("{}-ioc", o.side),
                "amount": o.qty, "filled-amount": o.qty, "filled-cash-amount": "18", "created-at": o.ms, "state": "filled" } }),
            Some((
                "GET /v1/order/orders/77/matchresults",
                json!({ "status": "ok", "data": [{ "filled-amount": o.qty, "filled-fees": "0.01", "fee-currency": "xbt" }] }),
            )),
        ),
        "poloniex" => (
            "GET /orders/cid:",
            json!({ "id": "77", "clientOrderId": o.client, "symbol": o.symbol, "side": up, "quantity": o.qty, "filledQuantity": o.qty,
                "filledAmount": "18", "state": "FILLED", "createTime": o.ms }),
            Some(("GET /orders/77/trades", json!([{ "quantity": o.qty, "feeAmount": "0.01", "feeCurrency": "XBT" }]))),
        ),
        "phemex" => (
            "GET /api-data/spots/orders/by-order-id?",
            json!({ "code": 0, "data": [{ "orderID": "77", "symbol": o.symbol, "side": o.side, "baseQtyEv": ev(o.qty), "cumBaseValueEv": ev(o.qty),
                "cumQuoteValueEv": ev("18"), "cumFeeEv": ev("0.01"), "feeCurrency": "XBT", "ordStatus": "Filled", "createTimeNs": o.ms * 1_000_000 }] }),
            None,
        ),
        _ => (
            "POST /0/private/ClosedOrders",
            json!({ "error": [], "result": { "closed": { "77": { "cl_ord_id": o.client, "status": "closed", "vol": o.qty, "vol_exec": o.qty,
                "price": "9", "fee": "0.01", "opentm": o.ms as f64 / 1000.0, "descr": { "pair": o.symbol, "type": o.side } } } } }),
            None,
        ),
    };
    e.srv.on(path, Some((200, body)));
    if let Some((p, b)) = fees {
        e.srv.on(p, Some((200, b)));
    }
}
