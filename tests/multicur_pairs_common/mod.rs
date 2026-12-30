//! Файл: tests/multicur_pairs_common/mod.rs
//! Что делает: стенд решения 770, П2 — настоящие адаптеры MULTI с двумя валютами: справочник пар и REST — локальный сервер
//! (tests/common/lost_reply_619.rs), поток стаканов — локальный WebSocket, который пишет, что ему прислали; в `live` он ещё и отдаёт
//! кадры подписанной пары.
//! Записано 29.12.2026 (tests/data/two_quotes_2026-12-29, README там же): справочник монеты с парами к USDT и USDC и пара обмена, кадры
//! потока обеих пар — все, кроме Bybit и Binance. Bybit и Binance серверам GitHub не отвечают (403 и 451): справочник Bybit —
//! запись 04.11.2026 (ADA-USDT, ADA-USDC, USDC-USDT), справочник Binance и кадры обеих бирж СОСТАВЛЕНЫ по документации.
//! Ставки, стаканы REST и ответы на ордер (replies.rs) составлены по документации: они приватные или с числами теста.
//! Кто вызывает: tests/multicur_{adapters,channels,orders,order_id,order_bytes}_770.rs. От чего зависит: tests/band_688_common, arb::venues, flate2.
#![allow(dead_code)]

pub mod feed;
pub mod replies;
pub mod wire;

use std::sync::{Arc, Mutex};

use arb::core::types::{Asset, Cash, Pair, Side, TradeRequest};
use arb::gateway::contract::Venue;
use arb::gateway::events::{MarketEvent, SpotPairState};
use arb::settings::value::Scope;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::mpsc::Receiver;

use crate::band_688_common as bench;
use crate::lost::Env;

pub const BASE: Cash = Cash::Base;

/// Биржи, которые держат пары к нескольким валютам (П2.1–П2.3): все, кроме CoinEx.
pub const MULTI: [&str; 13] =
    ["mexc", "kucoin", "bingx", "gate", "bybit", "binance", "bitget", "okx", "htx", "kraken", "phemex", "poloniex", "xt"];

/// Папка записи 29.12.2026.
pub const REC: &str = "tests/data/two_quotes_2026-12-29";

pub fn named(t: &str) -> Cash {
    Cash::Named(t.into())
}

pub fn pair(ticker: &str, cash: Cash) -> Pair {
    Pair::for_test(&Asset { chain: None, ticker: ticker.into(), contract: None }, cash)
}

/// Монета с парами к обеим валютам.
pub fn coin(v: &str) -> &'static str {
    match v {
        "mexc" => "CAKE",
        "bybit" => "ADA",
        "binance" => "FAR",
        "htx" => "ETH",
        "poloniex" => "XRP",
        _ => "LINK",
    }
}

/// Пара обмена USDC ↔ USDT: базовая — USDC, у Poloniex — USDT (пара обратная).
pub fn swap(v: &str) -> Pair {
    if v == "poloniex" { pair("USDT", named("USDC")) } else { pair("USDC", BASE) }
}

/// Строка справочника пары обмена.
pub fn swap_row(v: &str) -> Value {
    if v == "poloniex" { row(v, "USDT", "USDC") } else { row(v, "USDC", "USDT") }
}

/// Пары подписки: обмен, монета к USDT, монета к USDC.
pub fn three(v: &str) -> Vec<Pair> {
    vec![swap(v), pair(coin(v), BASE), pair(coin(v), named("USDC"))]
}

/// Имя пары в потоке стаканов.
pub fn topic(v: &str, ticker: &str, quote: &str) -> String {
    if v == "kraken" { format!("{ticker}/{quote}") } else { symbol(v, ticker, quote) }
}

/// Символ пары у биржи.
pub fn symbol(v: &str, ticker: &str, quote: &str) -> String {
    match v {
        "mexc" | "bybit" | "binance" | "bitget" | "kraken" => format!("{ticker}{quote}"),
        "htx" => format!("{ticker}{quote}").to_lowercase(),
        "phemex" => format!("s{ticker}{quote}"),
        "xt" => format!("{ticker}_{quote}").to_lowercase(),
        "gate" | "poloniex" => format!("{ticker}_{quote}"),
        _ => format!("{ticker}-{quote}"),
    }
}

/// Поле символа в строке справочника.
fn key(v: &str) -> &'static str {
    match v {
        "gate" => "id",
        "okx" => "instId",
        "kraken" => "altname",
        _ => "symbol",
    }
}

/// Записанные строки справочника биржи.
fn recorded(v: &str) -> Vec<Value> {
    let (file, path) = match v {
        "bybit" => ("tests/data/cex_samples_2026_11_04/bybit_instruments_spot.json".to_string(), "/result/list"),
        "gate" => (format!("{REC}/gate_pairs.json"), ""),
        "mexc" => (format!("{REC}/mexc_pairs.json"), "/symbols"),
        "bingx" => (format!("{REC}/bingx_pairs.json"), "/data/symbols"),
        "poloniex" => (format!("{REC}/poloniex_pairs.json"), ""),
        "phemex" => (format!("{REC}/phemex_pairs.json"), "/data/products"),
        "xt" => (format!("{REC}/xt_pairs.json"), "/result/symbols"),
        // У Kraken пары лежат объектом «имя → пара».
        "kraken" => {
            let all = bench::recorded(&format!("{REC}/kraken_pairs.json"));
            return all["result"].as_object().unwrap().values().cloned().collect();
        }
        _ => (format!("{REC}/{v}_pairs.json"), "/data"),
    };
    bench::recorded(&file).pointer(path).unwrap().as_array().unwrap().clone()
}

/// Строка справочника Binance — составлена по документации (rest-api.md, filters.md); шаг цены у пары к USDC мельче.
fn binance_row(ticker: &str, quote: &str) -> Value {
    let tick = if quote == "USDC" { "0.00001" } else { "0.0001" };
    json!({"symbol": symbol("binance", ticker, quote), "status": "TRADING", "baseAsset": ticker, "quoteAsset": quote,
        "orderTypes": ["LIMIT", "MARKET"], "isSpotTradingAllowed": true, "permissionSets": [["SPOT"]], "filters": [
            {"filterType": "PRICE_FILTER", "minPrice": "0.00001", "maxPrice": "1000", "tickSize": tick},
            {"filterType": "LOT_SIZE", "minQty": "1", "maxQty": "900000", "stepSize": "1"},
            {"filterType": "NOTIONAL", "minNotional": "5", "applyMinToMarket": true, "maxNotional": "9000000", "applyMaxToMarket": false,
             "avgPriceMins": 5}]})
}

/// Строка справочника пары.
pub fn row(v: &str, ticker: &str, quote: &str) -> Value {
    if v == "binance" {
        return binance_row(ticker, quote);
    }
    let s = symbol(v, ticker, quote);
    let mut r = recorded(v).into_iter().find(|r| r[key(v)] == s.as_str()).unwrap_or_else(|| panic!("{v} {s}"));
    if v == "xt" && quote == "USDT" {
        // У XT ставка — в справочнике; в записи обе 0,002: число теста — у пар разное.
        r["takerFeeRate"] = json!("0.001");
    }
    r
}

/// Ломает у строки справочника шаг цены.
pub fn broken(v: &str, mut r: Value) -> Value {
    let field = match v {
        "mexc" => "/quotePrecision",
        "kucoin" => "/priceIncrement",
        "gate" => "/precision",
        "bybit" => "/priceFilter/tickSize",
        "binance" => "/filters/0/tickSize",
        "bitget" => "/pricePrecision",
        "okx" => "/tickSz",
        "htx" => "/pp",
        "kraken" => "/tick_size",
        "phemex" => "/quoteTickSizeEv",
        "poloniex" => "/symbolTradeLimit/priceScale",
        "xt" => "/filters/0/sellPriceLimitCoefficient",
        _ => "/tickSize",
    };
    *r.pointer_mut(field).unwrap() = json!("не число");
    r
}

/// Справочник биржи из этих строк.
pub fn listing(e: &Env, v: &str, rows: Vec<Value>) {
    let names: Vec<Value> = rows.iter().map(|r| r[key(v)].clone()).collect();
    let on = |start: &str, body: Value| e.srv.on(start, Some((200, body)));
    let body = match v {
        "kucoin" => json!({"code": "200000", "data": rows}),
        "mexc" => {
            on("GET /api/v3/selfSymbols", json!({"code": 200, "data": names, "msg": null}));
            json!({"symbols": rows})
        }
        "binance" => json!({"symbols": rows}),
        "gate" => json!(rows),
        "bybit" => json!({"retCode": 0, "retMsg": "OK", "result": {"category": "spot", "list": rows}, "time": 1}),
        "bitget" => {
            let all = bench::recorded(&format!("{REC}/bitget_instruments.json"));
            let mine: Vec<&Value> = all["data"].as_array().unwrap().iter().filter(|r| names.contains(&r["symbol"])).collect();
            on("GET /api/v3/market/instruments", json!({"code": "00000", "msg": "success", "data": mine}));
            json!({"code": "00000", "msg": "success", "data": rows})
        }
        "okx" => json!({"code": "0", "msg": "", "data": rows}),
        "htx" => json!({"status": "ok", "data": rows, "ts": "1", "full": 1}),
        "kraken" => {
            let by_name = rows.iter().map(|r| (r["altname"].as_str().unwrap().to_string(), r.clone()));
            json!({"error": [], "result": by_name.collect::<serde_json::Map<_, _>>()})
        }
        "phemex" => {
            let all = bench::recorded(&format!("{REC}/phemex_pairs.json"));
            json!({"code": 0, "msg": "", "data": {"currencies": all["data"]["currencies"], "products": rows}})
        }
        "poloniex" => json!(rows),
        "xt" => json!({"rc": 0, "mc": "SUCCESS", "ma": [], "result": {"time": 1, "version": "1", "symbols": rows}}),
        _ => json!({"code": 0, "msg": "", "data": {"symbols": rows}}),
    };
    on(listing_path(v), body);
}

/// Начало запроса справочника пар.
pub fn listing_path(v: &str) -> &'static str {
    match v {
        "kucoin" => "GET /api/v2/symbols",
        "mexc" | "binance" => "GET /api/v3/exchangeInfo",
        "gate" => "GET /spot/currency_pairs",
        "bybit" => "GET /v5/market/instruments-info",
        "bitget" => "GET /api/v2/spot/public/symbols",
        "okx" => "GET /api/v5/public/instruments",
        "htx" => "GET /v1/settings/common/market-symbols",
        "kraken" => "GET /0/public/AssetPairs",
        "phemex" => "GET /public/products",
        "poloniex" => "GET /markets ",
        "xt" => "GET /v4/public/symbol",
        _ => "GET /openApi/spot/v1/common/symbols",
    }
}

/// Начало запроса ставки пары (у KuCoin и Bitget — всех пар).
pub fn fee_path(v: &str) -> &'static str {
    match v {
        "kucoin" => "GET /api/v1/trade-fees",
        "mexc" => "GET /api/v3/tradeFee?",
        "gate" => "GET /wallet/fee?",
        "bybit" => "GET /v5/account/fee-rate?",
        "binance" => "GET /api/v3/account/commission?",
        "bitget" => "GET /api/v2/common/all-trade-rate?",
        "okx" => "GET /api/v5/account/trade-fee?",
        "htx" => "GET /v2/reference/transact-fee-rate?",
        "kraken" => "POST /0/private/TradeVolume",
        "phemex" => "GET /api-data/spots/fee-rate?",
        "poloniex" => "GET /feeinfo",
        // У XT ставка приходит со справочником.
        "xt" => "GET /v4/public/symbol",
        _ => "GET /openApi/spot/v1/user/commissionRate",
    }
}

/// Ставки: у пары к USDC — 0,002, у остальных — 0,001.
fn fees(e: &Env, v: &str) {
    if v == "xt" {
        return;
    }
    let (usdt, usdc) = (symbol(v, coin(v), "USDT"), symbol(v, coin(v), "USDC"));
    // Phemex спрашивает ставки по валюте, а не по символу.
    let second = if v == "phemex" { "quoteCurrency=USDC" } else { usdc.as_str() };
    for (s, r, has) in [(&usdt, "0.001", ""), (&usdc, "0.002", second)] {
        let one = |s: &str, r: &str| json!({"symbol": s, "takerFeeRate": r, "makerFeeRate": r});
        let both = json!([one(&usdt, "0.001"), one(&usdc, "0.002"), one(&symbol(v, "USDC", "USDT"), "0.001")]);
        let x: f64 = r.parse().unwrap();
        let body = match v {
            "kucoin" => json!({"code": "200000", "data": both}),
            "bitget" => json!({"code": "00000", "msg": "success", "data": both}),
            "mexc" => json!({"code": 0, "msg": "", "data": {"makerCommission": x, "takerCommission": x}}),
            "gate" => json!({"taker_fee": r, "maker_fee": r, "gt_discount": false, "gt_taker_fee": "0", "gt_maker_fee": "0"}),
            "bybit" => json!({"retCode": 0, "retMsg": "OK", "result": {"list": [one(s, r), one("USDCUSDT", "0.001")]}, "time": 1}),
            "binance" => json!({"symbol": s, "standardCommission": {"maker": r, "taker": r, "buyer": "0", "seller": "0"}}),
            "okx" => json!({"code": "0", "msg": "", "data": [{"taker": format!("-{r}"), "maker": format!("-{r}")}]}),
            "htx" => {
                let one = |s: &str, r: &str| json!({"symbol": s, "makerFeeRate": r, "takerFeeRate": r, "actualMakerRate": r, "actualTakerRate": r});
                json!({"code": 200, "data": [one(&usdt, "0.001"), one(&usdc, "0.002"), one("usdcusdt", "0.001")]})
            }
            // Ставки — в процентах.
            "kraken" => json!({"error": [], "result": {"fees": {&usdt: {"fee": "0.1"}, &usdc: {"fee": "0.2"}, "USDCUSDT": {"fee": "0.1"}}}}),
            "phemex" => {
                let one = |s: &str, r: i64| json!({"symbol": s, "takerFeeRateEr": r, "makerFeeRateEr": r});
                let own = if has.is_empty() { json!([one(&usdt, 100_000), one("sUSDCUSDT", 100_000)]) } else { json!([one(&usdc, 200_000)]) };
                json!({"code": 0, "msg": "", "data": {"symbolFeeRates": own}})
            }
            "poloniex" => json!({"trxDiscount": false, "makerRate": "0.001", "takerRate": "0.001",
                                 "specialFeeRates": [{"symbol": usdc, "makerRate": "0.002", "takerRate": "0.002"}]}),
            _ => json!({"code": 0, "msg": "", "data": {"takerCommissionRate": x, "makerCommissionRate": x}}),
        };
        e.srv.on_has(fee_path(v), has, Some((200, body)));
    }
}

/// Начало запроса стакана REST.
pub fn book_path(v: &str) -> &'static str {
    match v {
        "kucoin" => "GET /api/v1/market/orderbook/level2_",
        "mexc" | "binance" => "GET /api/v3/depth?",
        "gate" => "GET /spot/order_book?",
        "bybit" => "GET /v5/market/orderbook?",
        "bitget" => "GET /api/v2/spot/market/orderbook?",
        "okx" => "GET /api/v5/market/books?",
        "htx" => "GET /market/depth?",
        "kraken" => "GET /0/public/Depth?",
        "phemex" => "GET /md/orderbook?",
        "poloniex" => "GET /markets/",
        "xt" => "GET /v4/public/depth?",
        _ => "GET /openApi/spot/v1/market/depth",
    }
}

/// Стаканы REST: у пары к USDC лучший покупатель 2, у остальных — 1.
fn books(e: &Env, v: &str) {
    let body = |bid: &str| {
        let book = json!({"bids": [[bid, "1000"]], "asks": [["3", "1000"]], "lastUpdateId": 1, "sequence": "1", "time": 1, "ts": "1"});
        match v {
            "kucoin" => json!({"code": "200000", "data": book}),
            "mexc" | "binance" => book,
            "gate" => json!({"id": 1, "current": 1, "update": 1, "bids": book["bids"], "asks": book["asks"]}),
            "bybit" => json!({"retCode": 0, "retMsg": "OK", "result": {"b": book["bids"], "a": book["asks"], "ts": 1, "u": 1, "seq": 1}, "time": 1}),
            "bitget" => json!({"code": "00000", "msg": "success", "data": book}),
            "okx" => json!({"code": "0", "msg": "", "data": [{"bids": [[bid, "1000", "0", "1"]], "asks": [["3", "1000", "0", "1"]], "ts": "1"}]}),
            "htx" => json!({"status": "ok", "ts": 1, "tick": {"ts": 1, "version": 1, "bids": book["bids"], "asks": book["asks"]}}),
            "kraken" => json!({"error": [], "result": {"PAIR": {"bids": [[bid, "1000", 1]], "asks": [["3", "1000", 1]]}}}),
            "phemex" => {
                let e8 = 100_000_000i64;
                let sides = json!({"bids": [[bid.parse::<i64>().unwrap() * e8, 1000 * e8]], "asks": [[3 * e8, 1000 * e8]]});
                json!({"error": null, "id": 0, "result": {"book": sides, "depth": 30, "sequence": 1, "timestamp": 1, "type": "snapshot"}})
            }
            "poloniex" => json!({"time": 1, "scale": "0.1", "bids": [bid, "1000"], "asks": ["3", "1000"], "ts": 1}),
            "xt" => json!({"rc": 0, "mc": "SUCCESS", "ma": [], "result": {"timestamp": 1, "lastUpdateId": 1, "bids": book["bids"], "asks": book["asks"]}}),
            _ => json!({"code": 0, "msg": "", "data": {"bids": book["bids"], "asks": book["asks"], "ts": 1}}),
        }
    };
    e.srv.on(book_path(v), Some((200, body("1"))));
    e.srv.on_has(book_path(v), &symbol(v, coin(v), "USDC"), Some((200, body("2"))));
}

/// Другой ID того же вида и длины: каждая цифра сдвинута. Свой ID биржи — миллисекунды и номер сделки: подготовка и ордер в одну миллисекунду дали бы
/// одинаковый, и подмена ID ядра осталась бы незаметной.
pub fn other_id(id: &str) -> String {
    let next = |c: char| c.to_digit(10).map_or(c, |d| char::from_digit((d + 5) % 10, 10).unwrap());
    let other: String = id.chars().map(next).collect();
    assert_ne!(other, id);
    other
}

/// Что прислал адаптер в поток: номер соединения и сообщение.
pub type Sent = Arc<Mutex<Vec<(usize, String)>>>;

/// Биржа с парами монеты к USDT и USDC и парой обмена USDC/USDT.
pub struct Shop {
    pub v: &'static str,
    pub e: Env,
    pub x: Arc<dyn Venue>,
    pub sent: Sent,
}

/// Поток стаканов молчит.
pub async fn shop(test: &str, v: &'static str) -> Shop {
    open(test, v, false).await
}

/// Поток стаканов отдаёт кадры каждой подписанной пары.
pub async fn live(test: &str, v: &'static str) -> Shop {
    open(test, v, true).await
}

async fn open(test: &str, v: &'static str, frames: bool) -> Shop {
    let e = bench::env(&format!("770-{test}"), v, None, None).await;
    let c = coin(v);
    listing(&e, v, vec![row(v, c, "USDT"), row(v, c, "USDC"), swap_row(v)]);
    fees(&e, v);
    books(&e, v);
    let (url, sent) = feed::ws(v, frames).await;
    if v == "kucoin" {
        let mut bullet = bench::recorded("tests/data/cex_samples_2026_11_04/kucoin_bullet_public.json");
        bullet["data"]["instanceServers"][0]["endpoint"] = json!(url);
        e.srv.on("POST /api/v1/bullet-public", Some((200, bullet)));
    }
    // Уровни — те, что у записанных каналов; у Binance не больше 5 сообщений в секунду, у OKX ping чаще 30 с.
    let levels = match v {
        "kucoin" | "bybit" => 50,
        "bitget" => 15,
        "kraken" => 10,
        "okx" => 5,
        _ => 20,
    };
    let set = [
        ("venue.ws_url", json!(url)),
        ("venue.fee_requests_per_sec", json!(100)),
        ("venue.fee_cache_s", json!(3600)),
        ("venue.fee_deduction", json!("coin")),
        ("feed.stale_after_ms", json!(60000)),
        ("venue.book_stale_ms", json!(60000)),
        ("venue.book_interval", json!("100ms")),
        ("venue.depth_levels", json!(levels)),
        ("venue.ws_subs_per_sec", json!(if v == "binance" { 4 } else { 10 })),
        ("venue.ws_streams_per_msg", json!(10)),
        ("venue.ws_connects_per_sec", json!(3)),
        ("venue.ws_symbols_per_conn", json!(10)),
        ("venue.ws_max_conns", json!(5)),
        ("venue.book_stream", json!("depth")),
        ("venue.depth_snapshot_per_sec", json!(10)),
        ("venue.fee_symbols_per_req", json!(10)),
        ("venue.fee_pairs_per_request", json!(10)),
        ("venue.ws_ping_ms", json!(20000)),
        ("venue.ws_silence_ms", json!(60000)),
        ("venue.ws_reconnect_pause_ms", json!(60000)),
    ];
    let s = Shop { v, x: bench::venue(&e, v), e, sent };
    for (k, value) in set {
        s.set(k, value).await;
    }
    s
}

impl Shop {
    pub async fn set(&self, k: &'static str, value: Value) {
        self.e.settings.set(k, Scope::Venue(self.v.into()), Some(value), "тест").await.unwrap();
    }

    /// Подписка. Возвращает: канал событий и состояние пар из первого SpotPairs.
    pub async fn subscribe(&self, pairs: Vec<Pair>, loaded: &[&str]) -> (Receiver<MarketEvent>, Vec<String>, Vec<SpotPairState>) {
        let (tx, mut rx) = tokio::sync::mpsc::channel(256);
        self.x.subscribe_market(pairs, loaded.iter().map(|q| q.to_string()).collect(), tx).await.unwrap();
        loop {
            if let MarketEvent::SpotPairs { tickers, pairs, .. } = rx.recv().await.expect("событие пар") {
                return (rx, tickers, pairs);
            }
        }
    }

    /// Запрос ордера ядра на 100 монет по 1.
    pub fn ask(&self, on: &Pair, side: Side) -> TradeRequest {
        TradeRequest {
            venue: self.x.id(),
            asset: on.asset().clone(),
            side,
            qty: Decimal::ONE_HUNDRED,
            worst_price: arb::core::types::OwnPx::for_test(Decimal::ONE),
            deal_id: "d770".into(),
            route: None,
            exit_position: side == Side::Sell,
            remeasure: None,
            cash: on.cash().clone(),
            client_id: None,
        }
    }

    /// Ордер на покупку. Ответа на него у сервера нет: проверяется, что ушло.
    pub async fn buy(&self, on: &Pair) -> arb::gateway::errors::GatewayResult<arb::core::types::TradeResult> {
        self.x.trade(self.ask(on, Side::Buy)).await
    }

    /// Отправленные ордера.
    pub fn orders(&self) -> Vec<String> {
        bench::orders(&self.e, self.v)
    }

    /// Есть ли в запросе этот символ целиком.
    pub fn has(&self, request: &str, ticker: &str, quote: &str) -> bool {
        let s = symbol(self.v, ticker, quote);
        ["symbol", "currency_pair", "instId", "pair"]
            .iter()
            .any(|k| [format!("{k}={s}&"), format!("{k}={s} "), format!("\"{k}\":\"{s}\"")].iter().any(|x| request.contains(x)))
    }

    /// Номера соединений, куда ушли сообщения с этим куском; регистр не важен: у Binance имена потоков строчные.
    pub fn sent_with(&self, has: &str) -> Vec<usize> {
        let has = has.to_lowercase();
        self.sent.lock().unwrap().iter().filter(|(_, m)| m.to_lowercase().contains(&has)).map(|(c, _)| *c).collect()
    }

    /// Ждёт, пока в потоке не станет столько сообщений с этим куском. Возвращает: их номера соединений.
    pub async fn wait_sent(&self, has: &str, n: usize) -> Vec<usize> {
        for _ in 0..400 {
            let got = self.sent_with(has);
            if got.len() >= n {
                return got;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("{}: «{has}» — меньше {n}: {:?}", self.v, self.sent.lock().unwrap());
    }

    /// Сколько раз прочитан справочник пар.
    pub fn listings(&self) -> usize {
        self.e.srv.hits(listing_path(self.v))
    }
}
