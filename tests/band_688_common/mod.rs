//! Файл: tests/band_688_common/mod.rs
//! Что делает: стенд решения 688 — настоящие адаптеры 13 бирж ходят в локальный сервер (tests/common/lost_reply_619.rs). Справочники
//! пар — записанные строки (tests/data); у Binance и CoinEx составлены по документации. Отказы: тексты HTX, BingX и MEXC — вид
//! записан, у HTX число — параметр теста; остальные — ПРОВЕРКА МЕХАНИЗМА, СОСТАВЛЕНО ПО ДОКУМЕНТАЦИИ (ссылки — errors.rs биржи).
//! WebSocket не подключён: свежего стакана в памяти нет (со стаканом — feed.rs).
//! Кто вызывает: tests/band_{venues,book,stack}_688.rs.
//! От чего зависит: arb::venues, tests/common/lost_reply_619.rs, tests/cex_public_common.
#![allow(dead_code)]

pub mod feed;

use std::sync::Arc;

use arb::core::types::{Asset, Side, TradeRequest, VenueId};
use arb::gateway::contract::Venue;
use arb::settings::value::Scope;
use arb::venues::*;
use rust_decimal::Decimal;
use serde_json::{Value, json};

use crate::cex_public_common::read;
use crate::lost::{self, Env};

/// Предел ордеров сверх первого — существующая настройка.
pub const MAX: &str = "stuck.unsent_retries_max";
pub const ALL: [&str; 13] =
    ["binance", "bingx", "bitget", "bybit", "coinex", "gate", "htx", "kucoin", "mexc", "okx", "phemex", "poloniex", "xt"];

pub fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

/// Что у биржи своё в этом стенде.
pub struct Case {
    /// Монета.
    pub coin: &'static str,
    /// Начало строки запроса постановки ордера.
    pub place: &'static str,
    /// Количество и отклонённая цена.
    pub qty: &'static str,
    pub worst: &'static str,
    /// Цена нового ордера; None — ни числа, ни предела, ни стакана: нового ордера нет.
    pub next: Option<&'static str>,
    /// Запрос официального предела; None — предел не запрашивается.
    pub asks: Option<&'static str>,
}

pub fn case(v: &str) -> Case {
    let c = |coin, place, next, asks| Case { coin, place, qty: "100", worst: "1", next, asks };
    match v {
        "binance" => c("FAR", "POST /api/v3/order?", Some("1.8"), Some("GET /api/v3/referencePrice?")),
        // Шаг цены CAKE — 0,001: предел 0,003025 вверх до шага.
        "bingx" => Case { qty: "10000", worst: "0.001", ..c("CAKE", "POST /openApi/spot/v1/trade/order", Some("0.004"), None) },
        "bitget" => c("CAKE", "POST /api/v2/spot/trade/place-order", Some("1.8"), None),
        "bybit" => c("CAKE", "POST /v5/order/create", Some("1.8"), None),
        "coinex" => c("FAR", "POST /v2/spot/order ", None, None),
        "gate" => c("CAKE", "POST /spot/orders ", Some("1.4"), Some("GET /spot/trades?")),
        "htx" => c("CAKE", "POST /v1/order/orders/place", Some("1.8"), None),
        "mexc" => c("CAKE", "POST /api/v3/order?", Some("1.8"), Some("GET /api/v3/ticker/price")),
        "okx" => c("SOL", "POST /api/v5/trade/order ", Some("1.8"), None),
        "kucoin" => c("CAKE", "POST /api/v1/hf/orders/sync", None, None),
        "phemex" => c("CAKE", "PUT /spot/orders/create", Some("1.8"), Some("GET /md/trade?")),
        "poloniex" => c("CAKE", "POST /orders ", None, None),
        // Kraken — только стенд решения 770: отказов по цене с числом у неё нет.
        "kraken" => c("LINK", "POST /0/private/AddOrder", None, None),
        "xt" => c("CAKE", "POST /v4/order ", Some("1.8"), Some("GET /v4/public/trade/recent?")),
        _ => unreachable!("{v}"),
    }
}

/// Отказ биржи по нижнему пределу цены 1,8 (у BingX — записанный текст с 0,003025).
pub fn refusal(v: &str) -> (u16, Value) {
    match v {
        "binance" => (400, json!({"code": -1013, "msg": "Filter failure: PERCENT_PRICE_BY_SIDE"})),
        "bingx" => (200, recorded("tests/data/deod_2026-12-23/errors.json")["price"].clone()),
        "bitget" => (400, json!({"code": "43008", "msg": "The current order price cannot be less than 1.8USDT", "data": null})),
        "bybit" => (200, json!({"retCode": 170194, "retMsg": "Sell order price cannot be lower than 1.8.", "result": {}, "time": 1})),
        "coinex" => (200, json!({"code": 3606, "data": {}, "message": "The price difference between the order price and the latest price is too large"})),
        "gate" => (201, json!({"id": "7", "status": "cancelled", "finish_as": "price_protect_cancelled", "side": "sell",
                               "amount": "100", "filled_amount": "0", "filled_total": "0", "fee": "0", "fee_currency": "USDT"})),
        "htx" => (200, json!({"status": "error", "err-code": "order-limitorder-price-min-error",
                              "err-msg": "Sell price cannot be lower than 1.8 USDT", "data": null})),
        "mexc" => (400, recorded("tests/data/mexc_price_range_2026-11-13/order_30087.json")),
        "okx" => (200, json!({"code": "1", "msg": "", "data": [{"ordId": "", "clOrdId": "x", "sCode": "51138",
                              "sMsg": "The lowest price limit for sell orders is 1.8."}]})),
        "phemex" => (200, json!({"code": 11055, "msg": "TE_PRICE_TOO_SMALL", "data": null})),
        "poloniex" => (400, json!({"code": 21311, "message": "Order price must be greater than min price"})),
        "kucoin" => (200, json!({"code": "102429", "msg": "User price is below the protection price"})),
        "xt" => (200, json!({"rc": 1, "mc": "ORDER_F0504", "ma": [], "result": null})),
        _ => unreachable!("{v}"),
    }
}

pub fn recorded(path: &str) -> Value {
    serde_json::from_str(&read(path).unwrap()).unwrap()
}

/// Строка справочника с этим символом.
fn row(list: &Value, key: &str, symbol: &str) -> Value {
    let all = list.as_array().unwrap();
    json!([all.iter().find(|r| r[key] == symbol).unwrap_or_else(|| panic!("{symbol}"))])
}

/// Окружение биржи: справочник, счёт, официальный предел; max — предел ордеров (None — не задан).
pub async fn env(test: &str, v: &'static str, tif: Option<&str>, max: Option<u64>) -> Env {
    let key = |k: &str| -> &'static str { Box::leak(format!("{v}.{k}").into_boxed_str()) };
    let mut keys = vec![(key("api_key"), "k"), (key("api_secret"), "c2VjcmV0")];
    if ["okx", "bitget", "kucoin"].contains(&v) {
        keys.push((key("api_passphrase"), "p"));
    }
    let (name, ioc) = match v {
        "mexc" => ("venue.order_type", "IMMEDIATE_OR_CANCEL"),
        "okx" => ("venue.order_type", "ioc"),
        "phemex" => ("venue.order_time_in_force", "ImmediateOrCancel"),
        "binance" | "bingx" | "bybit" | "kraken" | "kucoin" | "poloniex" | "xt" => ("venue.order_time_in_force", "IOC"),
        _ => ("venue.order_time_in_force", "ioc"),
    };
    let set = [
        (name, json!(tif.unwrap_or(ioc))),
        ("venue.my_trades_limit", json!(100)),
        ("venue.recv_window_ms", json!(5000)),
        ("venue.order_history_limit", json!(100)),
        ("venue.symbols_stale_s", json!(3600)),
        ("venue.pair_status_listed", json!("Listed")),
        ("venue.order_test_first", json!(false)),
        ("venue.api_key_version", json!("3")),
    ];
    let e = lost::env(&format!("688-{test}"), v, &keys, &set).await;
    if let Some(n) = max {
        e.settings.set(MAX, Scope::Global, Some(json!(n)), "тест").await.unwrap();
    }
    e.settings.set("sell.market_on_price_range", Scope::Global, Some(json!(true)), "тест").await.unwrap();
    pairs(&e, v);
    e
}

fn pairs(e: &Env, v: &str) {
    let on = |start: &str, body: Value| e.srv.on(start, Some((200, body)));
    match v {
        "binance" => {
            let f = json!({"filterType": "PERCENT_PRICE_BY_SIDE", "bidMultiplierUp": "5", "bidMultiplierDown": "0.2",
                           "askMultiplierUp": "5", "askMultiplierDown": "0.9", "avgPriceMins": 5});
            let filters = json!([
                {"filterType": "PRICE_FILTER", "minPrice": "0.00001", "maxPrice": "1000", "tickSize": "0.00001"},
                {"filterType": "LOT_SIZE", "minQty": "1", "maxQty": "900000", "stepSize": "1"},
                {"filterType": "NOTIONAL", "minNotional": "5", "applyMinToMarket": true, "maxNotional": "9000000",
                 "applyMaxToMarket": false, "avgPriceMins": 5}, f]);
            on("GET /api/v3/exchangeInfo", json!({"symbols": [{"symbol": "FARUSDT", "status": "TRADING", "baseAsset": "FAR",
                "quoteAsset": "USDT", "orderTypes": ["LIMIT", "MARKET"], "isSpotTradingAllowed": true,
                "permissionSets": [["SPOT"]], "filters": filters}]}));
            on("GET /api/v3/account?", json!({"permissions": ["SPOT"], "balances": []}));
            on("GET /api/v3/referencePrice?", json!({"symbol": "FARUSDT", "referencePrice": "2", "timestamp": 1}));
            on("GET /api/v3/avgPrice?", json!({"mins": 5, "price": "2", "closeTime": 1}));
        }
        "bingx" => {
            let x = recorded("tests/data/bingx_2026-10-24/symbols.json");
            let r = row(&x["data"]["symbols"], "symbol", "CAKE-USDT");
            on("GET /openApi/spot/v1/common/symbols", json!({"code": 0, "msg": "", "data": {"symbols": r}}));
        }
        "bitget" => {
            for (path, file) in [
                ("GET /api/v2/spot/public/symbols", "bitget_symbols_v2_usdc_2026-12-03"),
                ("GET /api/v3/market/instruments", "bitget_instruments_v3_usdc_2026-12-03"),
            ] {
                let x = recorded(&format!("tests/data/{file}.json"));
                on(path, json!({"code": "00000", "msg": "success", "data": row(&x["data"], "symbol", "CAKEUSDT")}));
            }
        }
        "bybit" => {
            let x = recorded("tests/data/cex_samples_2026_11_04/bybit_instruments_spot.json");
            let r = row(&x["result"]["list"], "symbol", "CAKEUSDT");
            on("GET /v5/market/instruments-info", json!({"retCode": 0, "retMsg": "OK", "result": {"category": "spot", "list": r}, "time": 1}));
        }
        "coinex" => {
            let r = json!([{"market": "FARUSDT", "base_ccy": "FAR", "quote_ccy": "USDT", "base_ccy_precision": 1,
                            "quote_ccy_precision": 4, "min_amount": "1", "status": "online", "is_api_trading_available": true}]);
            on("GET /v2/spot/market", json!({"code": 0, "data": r, "message": "OK"}));
        }
        "gate" => {
            on("GET /spot/currency_pairs", row(&recorded("gate_currency_pairs.json"), "id", "CAKE_USDT"));
            on("GET /account/detail", json!({"currency_pairs": []}));
            // Средняя 2 × (1 − down_rate 0,3) = 1,4.
            on("GET /spot/trades?", json!([{"id": "1", "price": "2", "amount": "1"}]));
        }
        "htx" => {
            let x = recorded("htx_market_symbols.json");
            on("GET /v1/settings/common/market-symbols", json!({"status": "ok", "data": row(&x["data"], "symbol", "cakeusdt"), "ts": "1", "full": 1}));
            on("GET /v1/account/accounts?", json!({"status": "ok", "data": [{"id": 901, "type": "spot", "subtype": "", "state": "working"}]}));
        }
        "mexc" => {
            on("GET /api/v3/exchangeInfo", recorded("tests/data/mexc_2026-11-02/exchange_info.json"));
            on("GET /api/v3/selfSymbols", json!({"code": 200, "data": ["CAKEUSDT"], "msg": null}));
            // Последняя 2,25 × (1 − 0,2) = 1,8.
            on("GET /api/v3/ticker/price", json!({"symbol": "CAKEUSDT", "price": "2.25"}));
        }
        "okx" => {
            let x = recorded("okx_instruments_spot.json");
            on("GET /api/v5/public/instruments", json!({"code": "0", "msg": "", "data": row(&x["data"], "instId", "SOL-USDT")}));
        }
        "kucoin" => {
            let x = recorded("tests/data/cex_samples_2026_11_04/kucoin_symbols_v2.json");
            on("GET /api/v2/symbols", json!({"code": "200000", "data": row(&x["data"], "symbol", "CAKE-USDT")}));
        }
        "phemex" => {
            // Последняя сделка — с наибольшим временем, стоит не первой: 2 × 90 % = 1,8. Составлено по документации.
            let deals = json!([[1000, "Sell", 900000000, 100], [3000, "Buy", 200000000, 100], [2000, "Sell", 700000000, 100]]);
            on("GET /md/trade?", json!({"error": null, "id": 0, "result": {"type": "snapshot", "sequence": 1, "symbol": "sCAKEUSDT", "trades": deals}}));
            let x = recorded("phemex_products.json");
            let money = |c| row(&x["data"]["currencies"], "currency", c)[0].clone();
            let data = json!({"currencies": [money("USDT"), money("CAKE")], "products": row(&x["data"]["products"], "symbol", "sCAKEUSDT")});
            on("GET /public/products", json!({"code": 0, "msg": "", "data": data}));
        }
        "kraken" => {}
        "poloniex" => on("GET /markets ", row(&recorded("poloniex_markets.json"), "symbol", "CAKE_USDT")),
        "xt" => {
            on("GET /v4/public/symbol", recorded("xt_symbol_cake_usdt.json"));
            // Последняя сделка — с наибольшим временем, стоит не первой: 9 × (1 − 0,8) = 1,8. Составлено по документации.
            let deals = json!([{"i": 1, "t": 1000, "p": "1", "q": "1", "v": "1", "b": true}, {"i": 3, "t": 3000, "p": "9", "q": "1", "v": "9", "b": true},
                               {"i": 2, "t": 2000, "p": "5", "q": "1", "v": "5", "b": false}]);
            on("GET /v4/public/trade/recent?", json!({"rc": 0, "mc": "SUCCESS", "ma": [], "result": deals}));
        }
        _ => unreachable!("{v}"),
    }
}

/// Настоящий адаптер биржи.
pub fn venue(e: &Env, v: &str) -> Arc<dyn Venue> {
    match v {
        "binance" => Arc::new(binance::Binance::new(crate::ctx_619!(binance, e, taps))),
        "bingx" => Arc::new(bingx::Bingx::new(crate::ctx_619!(bingx, e, taps))),
        "bitget" => Arc::new(bitget::Bitget::new(crate::ctx_619!(bitget, e))),
        "bybit" => Arc::new(bybit::Bybit::new(crate::ctx_619!(bybit, e, taps, private))),
        "coinex" => Arc::new(coinex::CoinEx::new(crate::ctx_619!(coinex, e))),
        "gate" => Arc::new(gate::Gate::new(crate::ctx_619!(gate, e, taps))),
        "htx" => Arc::new(htx::Htx::new(crate::ctx_619!(htx, e))),
        "kucoin" => Arc::new(kucoin::Kucoin::new(crate::ctx_619!(kucoin, e, taps))),
        "mexc" => Arc::new(mexc::Mexc::new(crate::ctx_619!(mexc, e, taps))),
        "okx" => Arc::new(okx::Okx::new(crate::ctx_619!(okx, e))),
        "phemex" => Arc::new(phemex::Phemex::new(crate::ctx_619!(phemex, e))),
        "kraken" => Arc::new(kraken::Kraken::new(crate::ctx_619!(kraken, e, lane))),
        "poloniex" => Arc::new(poloniex::Poloniex::new(crate::ctx_619!(poloniex, e))),
        "xt" => Arc::new(xt::Xt::new(crate::ctx_619!(xt, e))),
        _ => unreachable!("{v}"),
    }
}

/// Запрос ядра.
pub fn ask(v: &str, side: Side) -> TradeRequest {
    let c = case(v);
    TradeRequest {
        venue: VenueId(v.into()),
        asset: Asset { chain: None, ticker: c.coin.into(), contract: None },
        side,
        qty: d(c.qty),
        worst_price: arb::core::types::OwnPx::for_test(d(c.worst)),
        deal_id: "d688".into(),
        route: None,
        exit_position: side == Side::Sell,
        remeasure: None,
        cash: arb::core::types::Cash::Base,
        client_id: None,
    }
}

/// Поставленные ордера: строка запроса и тело.
pub fn orders(e: &Env, v: &str) -> Vec<String> {
    e.srv.all(case(v).place)
}

/// Есть ли в запросе ордера поле с этим числом (в теле JSON строкой или числом, в строке запроса — через «=»).
pub fn has(order: &str, value: &str) -> bool {
    [format!(":\"{value}\""), format!("={value}&"), format!(":{value},"), format!(":{value}}}")].iter().any(|x| order.contains(x))
}

/// Число так, как оно уходит на биржу: у Phemex — в масштабе 10^8.
pub fn wire(v: &str, value: &str) -> String {
    if v != "phemex" {
        return value.to_string();
    }
    (d(value) * Decimal::from(100_000_000)).normalize().to_string()
}

/// Строки журнала решения 688.
pub async fn notes(e: &Env) -> Vec<String> {
    let all = e.journal.list(1000, None).await.unwrap();
    let mine = all.into_iter().filter(|r| r.kind == "venue.order" && r.message.contains("решение 688"));
    mine.map(|r| r.message).collect()
}
