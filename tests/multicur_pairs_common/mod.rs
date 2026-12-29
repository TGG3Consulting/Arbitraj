//! Файл: tests/multicur_pairs_common/mod.rs
//! Что делает: стенд решения 770, П2.1 — настоящие адаптеры MEXC, KuCoin, BingX с двумя валютами: справочник пар и REST — локальный
//! сервер (tests/common/lost_reply_619.rs), поток стаканов — локальный WebSocket, который пишет, что ему прислали.
//! Справочник KuCoin записан 04.11.2026: ADA-USDT, ADA-USDC, USDC-USDT. Пар к USDC у MEXC и BingX в записях нет: вторая пара и пара
//! обмена — копии записанной CAKE-USDT с другими валютой и шагом (СОСТАВЛЕНО). Ставки и стаканы REST составлены по документации.
//! Кто вызывает: tests/multicur_{adapters,channels}_770.rs. От чего зависит: tests/band_688_common, arb::venues.
#![allow(dead_code)]

use std::sync::{Arc, Mutex};

use arb::core::types::{Asset, Cash, Pair, Side, TradeRequest};
use arb::gateway::contract::Venue;
use arb::gateway::events::{MarketEvent, SpotPairState};
use arb::settings::value::Scope;
use futures_util::{SinkExt, StreamExt};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::mpsc::Receiver;
use tokio_tungstenite::tungstenite::Message;

use crate::band_688_common as bench;
use crate::cex_public_common::read;
use crate::lost::Env;

pub const BASE: Cash = Cash::Base;

pub fn named(t: &str) -> Cash {
    Cash::Named(t.into())
}

pub fn pair(ticker: &str, cash: Cash) -> Pair {
    Pair::for_test(&Asset { chain: None, ticker: ticker.into(), contract: None }, cash)
}

/// Монета с парами к обеим валютам.
pub fn coin(v: &str) -> &'static str {
    if v == "kucoin" { "ADA" } else { "CAKE" }
}

/// Символ пары у биржи.
pub fn symbol(v: &str, ticker: &str, quote: &str) -> String {
    if v == "mexc" { format!("{ticker}{quote}") } else { format!("{ticker}-{quote}") }
}

/// Строка справочника: записанная или (MEXC, BingX) её копия с другими монетой, валютой и шагом цены.
pub fn row(v: &str, ticker: &str, quote: &str) -> Value {
    let find = |list: &Value, s: &str| list.as_array().unwrap().iter().find(|r| r["symbol"] == s).unwrap_or_else(|| panic!("{s}")).clone();
    let copy = (ticker, quote) != ("CAKE", "USDT");
    match v {
        "kucoin" => {
            let all: Value = serde_json::from_str(&read("tests/data/cex_samples_2026_11_04/kucoin_symbols_v2.json").unwrap()).unwrap();
            find(&all["data"], &symbol(v, ticker, quote))
        }
        "mexc" => {
            let mut r = find(&bench::recorded("tests/data/mexc_2026-11-02/exchange_info.json")["symbols"], "CAKEUSDT");
            if copy {
                r["symbol"] = json!(symbol(v, ticker, quote));
                r["baseAsset"] = json!(ticker);
                r["quoteAsset"] = json!(quote);
                r["quotePrecision"] = json!(4);
            }
            r
        }
        _ => {
            let mut r = find(&bench::recorded("tests/data/bingx_2026-10-24/symbols.json")["data"]["symbols"], "CAKE-USDT");
            if copy {
                r["symbol"] = json!(symbol(v, ticker, quote));
                r["tickSize"] = json!(0.0001);
            }
            r
        }
    }
}

/// Справочник биржи из этих строк.
pub fn listing(e: &Env, v: &str, rows: Vec<Value>) {
    let names: Vec<Value> = rows.iter().map(|r| r["symbol"].clone()).collect();
    let on = |start: &str, body: Value| e.srv.on(start, Some((200, body)));
    match v {
        "kucoin" => on(LISTING.0, json!({"code": "200000", "data": rows})),
        "mexc" => {
            on(LISTING.1, json!({"symbols": rows}));
            on("GET /api/v3/selfSymbols", json!({"code": 200, "data": names, "msg": null}));
        }
        _ => on(LISTING.2, json!({"code": 0, "msg": "", "data": {"symbols": rows}})),
    }
}

/// Начала запросов справочника: KuCoin, MEXC, BingX.
pub const LISTING: (&str, &str, &str) = ("GET /api/v2/symbols", "GET /api/v3/exchangeInfo", "GET /openApi/spot/v1/common/symbols");

/// Ставки: у пары к USDC — другие, чем у пары к USDT.
fn fees(e: &Env, v: &str) {
    let on = |start: &str, has: &str, body: Value| e.srv.on_has(start, has, Some((200, body)));
    let ada = |q: &str, r: &str| json!({"symbol": format!("ADA-{q}"), "takerFeeRate": r, "makerFeeRate": r});
    match v {
        "kucoin" => on("GET /api/v1/trade-fees", "", json!({"code": "200000", "data": [ada("USDT", "0.001"), ada("USDC", "0.002")]})),
        "mexc" => {
            on("GET /api/v3/tradeFee?", "", json!({"code": 0, "msg": "", "data": {"makerCommission": 0.001, "takerCommission": 0.001}}));
            on("GET /api/v3/tradeFee?", "CAKEUSDC", json!({"code": 0, "msg": "", "data": {"makerCommission": 0.002, "takerCommission": 0.002}}));
        }
        _ => {
            let r = |x: f64| json!({"code": 0, "msg": "", "data": {"takerCommissionRate": x, "makerCommissionRate": x}});
            on("GET /openApi/spot/v1/user/commissionRate", "", r(0.001));
            on("GET /openApi/spot/v1/user/commissionRate", "CAKE-USDC", r(0.002));
        }
    }
}

/// Стаканы REST: у пары к USDC лучший покупатель 2, у остальных — 1.
fn books(e: &Env, v: &str) {
    let book = |bid: &str| json!({"bids": [[bid, "1000"]], "asks": [["3", "1000"]], "lastUpdateId": 1, "sequence": "1", "time": 1, "ts": 1});
    let (path, wrap): (_, fn(Value) -> Value) = match v {
        "kucoin" => ("GET /api/v1/market/orderbook/level2_", |b| json!({"code": "200000", "data": b})),
        "mexc" => ("GET /api/v3/depth?", |b| b),
        _ => ("GET /openApi/spot/v1/market/depth", |b| json!({"code": 0, "msg": "", "data": b})),
    };
    e.srv.on_has(path, "", Some((200, wrap(book("1")))));
    e.srv.on_has(path, &symbol(v, coin(v), "USDC"), Some((200, wrap(book("2")))));
}

/// Что прислал адаптер в поток: номер соединения и сообщение.
pub type Sent = Arc<Mutex<Vec<(usize, String)>>>;

/// Локальный WebSocket: стаканов не шлёт, сообщения записывает. Возвращает: адрес, записи.
async fn ws(v: &'static str) -> (String, Sent) {
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}/", l.local_addr().unwrap());
    let sent = Sent::default();
    let all = sent.clone();
    tokio::spawn(async move {
        let mut n = 0;
        while let Ok((s, _)) = l.accept().await {
            n += 1;
            let (all, n) = (all.clone(), n);
            tokio::spawn(async move {
                let Ok(mut ws) = tokio_tungstenite::accept_async(s).await else { return };
                if v == "kucoin" {
                    let _ = ws.send(Message::Text(json!({"id": "w", "type": "welcome"}).to_string().into())).await;
                }
                while let Some(Ok(m)) = ws.next().await {
                    if let Message::Text(m) = m {
                        all.lock().unwrap().push((n, m.to_string()));
                    }
                }
            });
        }
    });
    (url, sent)
}

/// Биржа с парами монеты к USDT и USDC и парой обмена USDC/USDT.
pub struct Shop {
    pub v: &'static str,
    pub e: Env,
    pub x: Arc<dyn Venue>,
    pub sent: Sent,
}

pub async fn shop(test: &str, v: &'static str) -> Shop {
    let e = bench::env(&format!("770-{test}"), v, None, None).await;
    let c = coin(v);
    listing(&e, v, vec![row(v, c, "USDT"), row(v, c, "USDC"), row(v, "USDC", "USDT")]);
    fees(&e, v);
    books(&e, v);
    let (url, sent) = ws(v).await;
    if v == "kucoin" {
        let mut bullet = bench::recorded("tests/data/cex_samples_2026_11_04/kucoin_bullet_public.json");
        bullet["data"]["instanceServers"][0]["endpoint"] = json!(url);
        e.srv.on("POST /api/v1/bullet-public", Some((200, bullet)));
    }
    let set = [
        ("venue.ws_url", json!(url)),
        ("venue.fee_requests_per_sec", json!(100)),
        ("venue.fee_cache_s", json!(3600)),
        ("feed.stale_after_ms", json!(60000)),
        ("venue.book_stale_ms", json!(60000)),
        ("venue.depth_levels", json!(if v == "kucoin" { 50 } else { 20 })),
        ("venue.ws_subs_per_sec", json!(10)),
        ("venue.ws_symbols_per_conn", json!(10)),
        ("venue.ws_ping_ms", json!(60000)),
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

    /// Ордер на покупку 100 монет по 1. Ответа на него у сервера нет: проверяется, что ушло.
    pub async fn buy(&self, on: &Pair) -> arb::gateway::errors::GatewayResult<arb::core::types::TradeResult> {
        let req = TradeRequest {
            venue: self.x.id(),
            asset: on.asset().clone(),
            side: Side::Buy,
            qty: Decimal::ONE_HUNDRED,
            worst_price: arb::core::types::OwnPx::for_test(Decimal::ONE),
            deal_id: "d770".into(),
            route: None,
            exit_position: false,
            remeasure: None,
            cash: on.cash().clone(),
            client_id: None,
        };
        self.x.trade(req).await
    }

    /// Отправленные ордера.
    pub fn orders(&self) -> Vec<String> {
        bench::orders(&self.e, self.v)
    }

    /// Есть ли в запросе этот символ целиком.
    pub fn has(&self, request: &str, ticker: &str, quote: &str) -> bool {
        let s = symbol(self.v, ticker, quote);
        [format!("symbol={s}&"), format!("symbol={s} "), format!("\"symbol\":\"{s}\"")].iter().any(|x| request.contains(x))
    }

    /// Ждёт, пока в потоке не станет столько сообщений с этим куском. Возвращает: их номера соединений.
    pub async fn wait_sent(&self, has: &str, n: usize) -> Vec<usize> {
        for _ in 0..400 {
            let got: Vec<usize> = self.sent.lock().unwrap().iter().filter(|(_, m)| m.contains(has)).map(|(c, _)| *c).collect();
            if got.len() >= n {
                return got;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        panic!("{}: «{has}» — меньше {n}: {:?}", self.v, self.sent.lock().unwrap());
    }

    /// Сколько раз прочитан справочник пар.
    pub fn listings(&self) -> usize {
        let (k, m, b) = LISTING;
        self.e.srv.hits(match self.v {
            "kucoin" => k,
            "mexc" => m,
            _ => b,
        })
    }
}
