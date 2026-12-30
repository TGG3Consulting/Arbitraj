//! Б2 и Б3 критики 23.12.2026 на настоящем файле учёта: живая подпись держит сделку от любого другого маршрута и после
//! перезапуска, остаток и повтор после «не исполнен» продаются новой записью, исполненный итог не выдаётся дважды.
//! Ордер — записанный (fills_tests.rs); узла у испытания нет, поэтому нерешённый ордер всегда «исход неизвестен».
use super::{
    fills_tests::fills,
    ledger::{Marker, held, identity},
    prior::{pending, prior},
    recovery::empty,
};
use crate::{
    core::types::{Asset, DexRoute, RouteMode, Side, TradeRequest, TradeStatus},
    gateway::{errors::ErrorCode, settlement_intent as intent},
    settings::scope::Scope,
    storage::ledger_db::count_io,
    venues::bsc_dex::{
        hashflow::recovery_tests::{directory, parts},
        parts::Parts,
    },
};
use alloy_primitives::{B256, U256};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use std::path::Path;

pub(super) const DEAL: &str = "tristero-1";

pub(super) async fn open(dir: &Path) -> Parts {
    let p = parts(dir, 42161, fills()[0].order.owner).await;
    for (key, value) in [("dex.evm_chain_id", json!(42161)), ("tristero.settle_margin_s", json!(30))] {
        let scope = Scope::Venue(p.ctx.place.id.to_string());
        p.ctx.settings.set(key, scope, Some(value), "test").await.unwrap();
    }
    p
}

pub(super) fn request(p: &Parts, qty: i64) -> TradeRequest {
    TradeRequest {
        venue: p.ctx.venue(),
        asset: Asset { chain: None, contract: Some(fills()[0].order.q.src), ticker: "USDT".into() },
        side: Side::Sell,
        qty: Decimal::from(qty),
        worst_price: crate::core::types::OwnPx::for_test(Decimal::new(9, 1)),
        deal_id: DEAL.into(),
        route: None,
        exit_position: true,
        remeasure: None,
        cash: crate::core::types::Cash::Base,
        client_id: None,
    }
}

/// Записанный ордер со сроком в будущем (life секунд) — как перед публикацией.
pub(super) fn marker(p: &Parts, r: &TradeRequest, life: u64) -> Marker {
    let mut order = fills().swap_remove(0).order;
    order.q.deadline = chrono::Utc::now().timestamp() as u64 + life;
    Marker {
        key: identity(&p.ctx, r).unwrap(), account: p.ctx.account.clone().unwrap(), digest: order.digest(), order,
        side: Side::Sell, qty: r.qty, decimals: (6, 6), start: 1,
    }
}

pub(super) async fn record(p: &Parts, r: &TradeRequest, m: &Marker) {
    let db = p.ctx.journal.db();
    let writing = db.ledger().orders.tristero.begin(&m.key, m.row(DEAL)).unwrap();
    assert!(db.ledger().orders.tristero.begin(&m.key, m.row(DEAL)).is_none());
    let request = intent::Request::Order(Box::new(r.clone()));
    intent::scope(db, &m.key, request, intent::before_send(&m.pending())).await.unwrap();
    writing.recorded();
}

/// Итог в учёт, как recovery.rs reconcile: sold — сколько монет продано (0 — не исполнен).
async fn settle(p: &Parts, r: &TradeRequest, m: &Marker, sold: i64) {
    let db = p.ctx.journal.db();
    let entry = intent::load(db, &m.key).await.unwrap().unwrap();
    let mut fill = empty(r.clone(), m);
    if sold > 0 {
        fill.trade.status = TradeStatus::Filled;
        fill.trade.filled_qty = Decimal::from(sold);
        fill.trade.venue_ref = fills()[0].hash.to_string();
    }
    intent::confirm(db, &m.key, &entry, intent::Outcome::Order(Box::new(fill))).await.unwrap();
    db.ledger().orders.tristero.settled(&m.key);
}

/// Сделка ядра со списком продаж (Deal.sells), как её пишет core/ledger.rs save.
async fn deal(p: &Parts, venue_refs: &[String]) {
    let sells: Vec<Value> = venue_refs.iter().map(|v| json!({"venue_ref": v})).collect();
    let body = json!({"id": DEAL, "sells": sells}).to_string();
    let sql = "INSERT INTO core_state(kind,id,body,updated_at) VALUES('deal',?1,?2,'') ON CONFLICT(kind,id) DO UPDATE SET body=?2";
    p.ctx.journal.db().ledger().write(move |c| c.execute(sql, [DEAL, body.as_str()])).await.unwrap();
}

async fn archived(p: &Parts, m: &Marker) -> bool {
    let key = format!("{}/closed/{}", m.key, m.digest);
    let sql = "SELECT EXISTS(SELECT 1 FROM core_state WHERE id=?1)";
    p.ctx.journal.db().ledger().read(move |c| c.query_row(sql, [key], |r| r.get(0))).await.unwrap()
}

#[tokio::test]
async fn without_orders_nothing_reads_the_database() {
    let dir = directory("tristero-none", 42161);
    let p = open(&dir).await;
    let r = request(&p, 5);
    let ((found, waiting, coins), io) =
        count_io(async { (prior(&p, &r).await, pending(&p, DEAL).await, held(&p.ctx, r.asset.contract.unwrap())) }).await;
    assert!(found.unwrap().is_none() && waiting.unwrap().is_none() && coins.is_zero());
    assert_eq!(io, (0, 0));
}

#[tokio::test]
async fn live_signature_holds_the_deal_and_survives_a_restart() {
    let dir = directory("tristero-live", 42161);
    let m = {
        let p = open(&dir).await;
        let r = request(&p, 5);
        let m = marker(&p, &r, 300);
        record(&p, &r, &m).await;
        assert_eq!(held(&p.ctx, m.order.q.src), m.order.amount);
        m
    };
    // Перезапуск: между записью и публикацией или после неё — запись одна и та же, подпись могла уйти.
    let p = open(&dir).await;
    let (saved, found) = pending(&p, DEAL).await.unwrap().unwrap();
    assert_eq!((saved.qty, &found), (Decimal::from(5), &m.pending()));
    assert_eq!(held(&p.ctx, m.order.q.src), m.order.amount);
    // «Продать» и бот другим маршрутом, тем же и на другой объём — отказ с «чем найти».
    let other = DexRoute {
        mode: RouteMode::PancakeX(Some(B256::repeat_byte(1))), legs: vec![], block: 0, gas_units: 0, executable: true,
        exec_note: None,
    };
    for (qty, route) in [(5, None), (5, Some(other)), (3, None)] {
        let r = TradeRequest { route, ..request(&p, qty) };
        let e = prior(&p, &r).await.unwrap_err();
        assert_eq!((e.code, e.pending.as_deref()), (ErrorCode::OutcomeUnknown, Some(&m.pending())));
    }
    // Просроченная подпись монету больше не держит (исход сделки решает цепь отдельно).
    let late = marker(&p, &TradeRequest { deal_id: "old".into(), ..request(&p, 5) }, 0);
    let mut row = late.row("old");
    row.until -= 31;
    p.ctx.journal.db().ledger().orders.tristero.begin(&late.key, row).unwrap().recorded();
    assert_eq!(held(&p.ctx, m.order.q.src), m.order.amount);
}

#[tokio::test]
async fn unfilled_order_is_archived_and_the_next_attempt_is_a_new_record() {
    let dir = directory("tristero-unfilled", 42161);
    let p = open(&dir).await;
    let r = request(&p, 5);
    let m = marker(&p, &r, 300);
    record(&p, &r, &m).await;
    settle(&p, &r, &m, 0).await;
    assert_eq!(held(&p.ctx, m.order.q.src), U256::ZERO);
    assert!(prior(&p, &r).await.unwrap().is_none());
    assert!(archived(&p, &m).await);
    let next = marker(&p, &r, 400);
    assert_ne!(next.digest, m.digest);
    record(&p, &r, &next).await;
    assert_eq!(pending(&p, DEAL).await.unwrap().unwrap().1, next.pending());
}

#[tokio::test]
async fn filled_order_is_given_to_the_deal_once_and_the_remainder_sells_anew() {
    let dir = directory("tristero-filled", 42161);
    let p = open(&dir).await;
    let r = request(&p, 5);
    let m = marker(&p, &r, 300);
    record(&p, &r, &m).await;
    settle(&p, &r, &m, 5).await;
    // Исполнен, но в сделку не внесён: ни остаток, ни повтор другим путём не уходят; после перезапуска запись найдена.
    deal(&p, &[]).await;
    for qty in [5, 3] {
        assert_eq!(prior(&p, &request(&p, qty)).await.unwrap_err().code, ErrorCode::OutcomeUnknown);
    }
    assert!(pending(&p, DEAL).await.unwrap().is_some());
    // Внесён в продажи сделки: второй раз не выдаётся, остаток на ту же сумму — новая продажа.
    deal(&p, &[fills()[0].hash.to_string()]).await;
    assert!(pending(&p, DEAL).await.unwrap().is_none());
    assert!(prior(&p, &r).await.unwrap().is_none());
    assert!(archived(&p, &m).await);
    drop(p);
    let again = open(&dir).await;
    assert!(pending(&again, DEAL).await.unwrap().is_none());
}

type Reply = Box<dyn Fn(&str, &Value) -> Value + Send + Sync>;

/// Узел с ответами `reply` (метод, параметры) и настройки к нему.
async fn node(p: &Parts, reply: Reply) {
    use axum::{Json, Router, extract::State, routing::post};
    let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}/", server.local_addr().unwrap());
    let answer = |State(f): State<std::sync::Arc<Reply>>, Json(q): Json<Value>| async move {
        let result = match q["method"].as_str().unwrap() {
            "eth_chainId" => json!("0xa4b1"),
            method => f(method, &q["params"]),
        };
        Json(json!({"jsonrpc": "2.0", "id": q["id"], "result": result}))
    };
    let app = Router::new().route("/", post(answer)).with_state(std::sync::Arc::new(reply));
    tokio::spawn(async move { axum::serve(server, app).await.unwrap() });
    let own = Scope::Venue(p.ctx.place.id.to_string());
    for (key, scope, value) in [
        ("bsc.node_http_url", own.clone(), json!(url)), ("bsc.node_http_rps", own.clone(), json!(1000)), ("http.timeout_ms", Scope::Global, json!(3000)),
        ("http.body_idle_ms", Scope::Global, json!(5000)), ("http.total_ms", Scope::Global, json!(8000)), ("http.max_body_bytes", Scope::Global, json!(2_000_000)),
        ("send.deposit_confirmations", own.clone(), json!(1)), ("dex.chain", own, json!("arbitrum")),
    ] {
        p.ctx.settings.set(key, scope, Some(value), "test").await.unwrap();
    }
}

fn other_cash(r: &TradeRequest) -> TradeRequest {
    let other = crate::core::types::Cash::Token(Box::new(("X".into(), alloy_primitives::Address::repeat_byte(7))));
    TradeRequest { cash: other, ..r.clone() }
}

/// Решение 770: записанный ордер был за расчётную монету, новый запрос — за другую валюту. Поручение узнано, итог — в валюте ордера.
#[tokio::test]
async fn fact_is_in_the_currency_of_the_recorded_order() {
    let dir = directory("tristero-paid", 42161);
    let p = open(&dir).await;
    let r = request(&p, 5);
    let m = marker(&p, &r, 300);
    record(&p, &r, &m).await;
    // Голова позже срока ордера, nonce Permit2 не погашен.
    let time = m.order.q.deadline + 3600;
    node(&p, Box::new(move |method, _| match method {
        "eth_getBlockByNumber" => json!({"hash": B256::repeat_byte(9), "number": "0x64", "timestamp": format!("{time:#x}")}),
        "eth_call" => json!(B256::ZERO),
        x => panic!("лишний запрос {x}"),
    })).await;
    let done = super::recovery::reconcile(&p, other_cash(&r), &m.pending()).await.unwrap().unwrap();
    assert!(done.filled_qty.is_zero() && done.request.cash.is_base(), "{:?}", done.request.cash);
}

/// То же, ордер ИСПОЛНЕН: узел отвечает записью исполнения (fills.json). Новый запрос за другую валюту второй раз не продаёт и получает факт в валюте ордера —
/// и через prior, и через разбор исхода.
#[tokio::test]
async fn filled_order_is_given_in_its_own_currency() {
    let dir = directory("tristero-paid-filled", 42161);
    let p = open(&dir).await;
    let r = request(&p, 5);
    let (f, mut m) = (fills().swap_remove(0), marker(&p, &r, 300));
    // Срок и блок отправки — записи: голова узла стоит сразу за исполнением.
    (m.order, m.start) = (f.order.clone(), f.block - 4);
    m.digest = m.order.digest();
    record(&p, &r, &m).await;
    let raw = super::fills_tests::json_file("fills.json")["fills"][0].clone();
    let (block, hash) = (f.block, f.hash);
    node(&p, Box::new(move |method, q| {
        let number = |x: &Value| x.as_str().and_then(|s| u64::from_str_radix(s.trim_start_matches("0x"), 16).ok()).unwrap_or(block + 4);
        match method {
            "eth_blockNumber" => json!(format!("{:#x}", block + 4)),
            "eth_getBlockByNumber" => {
                let n = number(&q[0]);
                let id = if n == block { raw["receipt"]["blockHash"].clone() } else { json!(B256::from(U256::from(n))) };
                json!({"hash": id, "number": format!("{n:#x}"), "timestamp": raw["timestamp"].as_u64().map(|t| format!("{t:#x}")), "transactions": [hash]})
            }
            // nonceBitmap по блокам — из записи; блок, названный хешем, — голова.
            "eth_call" => raw["bitmaps"][number(&q[1]).to_string()].clone(),
            "eth_getLogs" => raw["receipt"]["logs"].clone(),
            "eth_getTransactionByHash" => raw["tx"].clone(),
            "eth_getTransactionReceipt" => {
                let mut x = raw["receipt"].clone();
                (x["transactionIndex"], x["effectiveGasPrice"]) = (json!("0x0"), json!("0x1"));
                x
            }
            x => panic!("лишний запрос {x}"),
        }
    })).await;
    let new = other_cash(&r);
    for done in [prior(&p, &new).await.unwrap().unwrap(), super::recovery::reconcile(&p, new.clone(), &m.pending()).await.unwrap().unwrap()] {
        assert_eq!((done.status, done.filled_qty, done.venue_ref), (TradeStatus::Filled, Decimal::from(5), hash.to_string()));
        assert!(done.avg_price > Decimal::ZERO && done.request.cash.is_base(), "{:?}", done.request.cash);
    }
}
