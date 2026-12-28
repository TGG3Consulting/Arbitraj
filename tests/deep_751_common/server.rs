//! Файл: tests/deep_751_common/server.rs
//! Что делает: локальный сервер XT для стенда решения 751 (шапка mod.rs). Каждый запрос стакана записывается своим limit.
//! Кто вызывает: tests/deep_751_common/mod.rs. От чего зависит: axum, запись tests/data/xt_live_2026-11-06.
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use rust_decimal::Decimal;
use serde_json::{Value, json};

pub type Levels = Vec<(Decimal, Decimal)>;
pub type Order = (Decimal, Decimal, Decimal, Decimal);

/// Состояние сервера.
#[derive(Default)]
pub struct Inner {
    pub book: Mutex<Levels>,
    /// limit каждого запроса стакана по порядку.
    pub limits: Mutex<Vec<u64>>,
    /// Ответ на запрос глубже обычного (limit > 20): 0 — обычный, иначе — код HTTP отказа.
    pub deny: Mutex<u16>,
    /// Ордера: (цена, количество, исполнено, сумма).
    pub orders: Mutex<Vec<Order>>,
    /// Стакан, который станет на бирже с приходом ордера (None — прежний минус исполненное).
    pub after: Mutex<Option<Levels>>,
    /// Ордер снимается без исполнения.
    pub empty: AtomicBool,
    /// Задержка ответа на глубокий запрос, мс.
    pub slow_ms: AtomicU64,
    pub coin: Mutex<Decimal>,
}

pub type Srv = Arc<Inner>;

impl Inner {
    /// Запросы стакана с этим limit.
    pub fn asked(&self, limit: u64) -> usize {
        self.limits.lock().unwrap().iter().filter(|x| **x == limit).count()
    }

    pub fn orders(&self) -> Vec<Order> {
        self.orders.lock().unwrap().clone()
    }

    pub fn put(&self, rows: &[(String, String)]) {
        *self.book.lock().unwrap() = parse(rows);
    }

    pub fn put_after(&self, rows: &[(String, String)]) {
        *self.after.lock().unwrap() = Some(parse(rows));
    }
}

fn parse(rows: &[(String, String)]) -> Levels {
    rows.iter().map(|(p, q)| (p.parse().unwrap(), q.parse().unwrap())).collect()
}

fn ok(result: Value) -> Response {
    Json(json!({"rc": 0, "mc": "SUCCESS", "ma": [], "result": result})).into_response()
}

/// Справочник стенда: пара wkc_usdt из живой записи pepe_usdt, шаг цены — 11 знаков, количество — целое.
pub fn pair_list() -> Value {
    let t = std::fs::read_to_string("tests/data/xt_live_2026-11-06/symbol_pepe.json").unwrap();
    let mut v: Value = serde_json::from_str(&t).unwrap();
    let mut one = v["symbols"][0].clone();
    one["symbol"] = json!("wkc_usdt");
    one["displayName"] = json!("WKC/USDT");
    one["baseCurrency"] = json!("wkc");
    one["pricePrecision"] = json!(11);
    one["quantityPrecision"] = json!(0);
    one["orderTypes"] = json!(["LIMIT", "MARKET"]);
    one["timeInForces"] = json!(["GTC", "IOC"]);
    one["filters"] = json!([{"filter": "QUOTE_QTY", "min": "5"}]);
    v["symbols"] = json!([one]);
    v
}

async fn depth(State(s): State<Srv>, Query(q): Query<HashMap<String, String>>) -> Response {
    let n: u64 = q["limit"].parse().unwrap();
    s.limits.lock().unwrap().push(n);
    // Снимок берётся в начале запроса: медленный ответ несёт старые строки.
    let rows: Vec<[String; 2]> = {
        let b = s.book.lock().unwrap();
        b.iter().take(n as usize).map(|(p, q)| [p.to_string(), q.to_string()]).collect()
    };
    if n > 20 {
        tokio::time::sleep(std::time::Duration::from_millis(s.slow_ms.load(Ordering::SeqCst))).await;
        let code = *s.deny.lock().unwrap();
        if code != 0 {
            return (StatusCode::from_u16(code).unwrap(), "{}").into_response();
        }
    }
    let now = chrono::Utc::now().timestamp_millis();
    ok(json!({"timestamp": now, "lastUpdateId": 1, "bids": rows, "asks": []}))
}

async fn order(State(s): State<Srv>, Json(b): Json<Value>) -> Response {
    let num = |k: &str| {
        let t = b[k].to_string();
        t.parse::<Decimal>().or_else(|_| Decimal::from_scientific(&t)).unwrap()
    };
    let (price, qty) = (num("price"), num("quantity"));
    let (mut got, mut sum) = (Decimal::ZERO, Decimal::ZERO);
    if !s.empty.load(Ordering::SeqCst) {
        let mut book = s.book.lock().unwrap();
        for (p, q) in book.iter_mut() {
            if got >= qty || *p < price {
                break;
            }
            let take = (*q).min(qty - got);
            *q -= take;
            got += take;
            sum += take * *p;
        }
        book.retain(|x| x.1 > Decimal::ZERO);
    }
    if let Some(b) = s.after.lock().unwrap().take() {
        *s.book.lock().unwrap() = b;
    }
    *s.coin.lock().unwrap() -= got;
    let mut all = s.orders.lock().unwrap();
    all.push((price, qty, got, sum));
    ok(json!({"orderId": format!("L{}", all.len())}))
}

async fn state(State(s): State<Srv>) -> Response {
    let (_, qty, got, sum) = *s.orders.lock().unwrap().last().unwrap();
    let state = if got == qty { "FILLED" } else { "CANCELED" };
    let avg = sum.checked_div(got).unwrap_or_default();
    ok(json!({"symbol": "wkc_usdt", "orderId": "L", "state": state, "type": "LIMIT", "side": "SELL",
        "origQty": qty.to_string(), "executedQty": got.to_string(), "leavingQty": (qty - got).to_string(),
        "avgPrice": avg.to_string(), "tradeQuote": sum.to_string(), "fee": "0", "feeCurrency": "usdt"}))
}

fn row(s: &Srv) -> Value {
    json!({"currency": "wkc", "availableAmount": s.coin.lock().unwrap().to_string(), "frozenAmount": "0"})
}

async fn balance(State(s): State<Srv>) -> Response {
    ok(row(&s))
}

async fn balances(State(s): State<Srv>) -> Response {
    ok(json!({"assets": [row(&s)]}))
}

/// Запускает сервер. Возвращает: адрес и состояние (на счёте — количество сделки стенда).
pub async fn serve(book: Vec<(String, String)>) -> (String, Srv) {
    let s: Srv = Default::default();
    s.put(&book);
    *s.coin.lock().unwrap() = super::d(super::Q);
    let app = Router::new()
        .route("/v4/public/depth", get(depth))
        .route("/v4/public/symbol", get(|| async { ok(pair_list()) }))
        .route("/v4/balance", get(balance))
        .route("/v4/balances", get(balances))
        .route("/v4/order", get(state).post(order))
        .with_state(s.clone());
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(l, app).await.unwrap() });
    (url, s)
}
