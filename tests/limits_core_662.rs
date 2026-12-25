//! Файл: tests/limits_core_662.rs
//! Что проверяет: решение 662 на живом ядре с настоящим адаптером Bybit и локальным сервером. Лимитная продажа отклонена по
//! цене → рыночная уменьшена до maxMarketOrderQty → остаток остаётся сделке, второго рыночного ордера нет — и у
//! автоматической продажи, и у «Продать сейчас». Справочник пар и стакан CAKE — ЗАПИСАНЫ 04.11.2026
//! (tests/data/cex_samples_2026_11_04: maxMarketOrderQty 2 819, maxLimitOrderQty 8 457); отказ 170194, успех постановки, состояние
//! ордера, баланс и ставка комиссии СОСТАВЛЕНЫ ПО ФОРМАТУ документации V5 (https://bybit-exchange.github.io/docs/v5/).
//!
//! Кто вызывает: cargo test. От чего зависит: tests/limits_662_common, tests/common/lost_reply_619.rs, arb::core, arb::venues::bybit.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod limits_662_common;

use std::sync::Arc;

use arb::core::Core;
use arb::core::deal::Step;
use arb::gateway::contract::Venue;
use arb::settings::value::Scope;
use arb::venues::bybit::{Bybit, ctx::Ctx};
use limits_662_common::*;
use serde_json::{Value, json};

const PLACE: &str = "POST /v5/order/create";
const MARKET: &str = "\"orderType\":\"Market\"";
const LIMIT: &str = "\"orderType\":\"Limit\"";

/// Ответ V5: {retCode, retMsg, result}.
fn ok(result: Value) -> Option<(u16, Value)> {
    Some((200, json!({"retCode": 0, "retMsg": "OK", "result": result, "time": 1})))
}

fn wallet(free: &str) -> Option<(u16, Value)> {
    ok(json!({"list": [{"accountType": "UNIFIED", "coin": [{"coin": "CAKE", "walletBalance": free, "locked": "0", "spotBorrow": "0"}]}]}))
}

/// Ядро с Bybit: 5 000 CAKE на счёте; LIMIT — отказ по цене, MARKET — исполнен целиком.
async fn stand(test: &str) -> (lost::Env, Core) {
    let set = [
        ("venue.recv_window_ms", json!(5000)),
        ("venue.my_trades_limit", json!(100)),
        ("venue.order_time_in_force", json!("IOC")),
        ("venue.fee_cache_s", json!(3600)),
        ("venue.fee_requests_per_sec", json!(10)),
        ("feed.stale_after_ms", json!(30000)),
        ("venue.book_stale_ms", json!(5000)),
        ("venue.ws_url", json!("ws://127.0.0.1:9")),
        ("venue.depth_levels", json!(50)),
        ("venue.ws_subs_per_sec", json!(2)),
        ("venue.ws_symbols_per_conn", json!(10)),
        ("venue.ws_ping_ms", json!(20000)),
        ("venue.ws_silence_ms", json!(30000)),
        ("venue.ws_reconnect_pause_ms", json!(60000)),
    ];
    let e = lost::env(test, "bybit", &[("bybit.api_key", "k"), ("bybit.api_secret", "s")], &set).await;
    let read = |f: &str| {
        let text = std::fs::read_to_string(format!("tests/data/cex_samples_2026_11_04/{f}")).unwrap();
        Some((200, serde_json::from_str::<Value>(&text).unwrap()))
    };
    let s = &e.srv;
    s.on("GET /v5/market/instruments-info?", read("bybit_instruments_spot.json"));
    s.on("GET /v5/market/orderbook?", read("bybit_orderbook_CAKEUSDT.json"));
    s.on("GET /v5/account/fee-rate?", ok(json!({"list": [{"symbol": "CAKEUSDT", "takerFeeRate": "0.001", "makerFeeRate": "0.001"}]})));
    s.on("GET /v5/account/wallet-balance?", wallet("5000"));
    let refuse = json!({"retCode": 170194, "retMsg": "Sell order price cannot be lower than 1.89.", "result": {}});
    s.on_has(PLACE, LIMIT, Some((200, refuse)));
    s.on_has(PLACE, MARKET, ok(json!({"orderId": "M1", "orderLinkId": "x"})));
    // Продано 2 819 — на счёте 2 181.
    s.after(PLACE, MARKET, "GET /v5/account/wallet-balance?", wallet("2181"));
    let order = json!({"orderId": "M1", "symbol": "CAKEUSDT", "side": "Sell", "orderType": "Market", "orderStatus": "Filled",
                       "qty": "2819", "cumExecQty": "2819", "cumExecValue": "5323.9", "cumFeeDetail": {"USDT": "5.3239"}});
    s.on("GET /v5/order/realtime?", ok(json!({"list": [order]})));
    e.settings.set(arb::core::sell_range::ON, Scope::Global, Some(json!(true)), "тест").await.unwrap();
    let ctx = Ctx::new(e.settings.clone(), e.vault.clone(), reqwest::Client::new(), e.journal.clone(), e.raw.clone());
    let v: Arc<dyn Venue> = Arc::new(Bybit::new(ctx));
    with_fees(&v, "CAKE").await;
    let c = core(&e, v).await;
    (e, c)
}

/// LIMIT на 5 000, рыночный ровно один и на 2 819, LIMIT на остаток 2 181 снова отклонён — рыночного больше нет, человек.
fn check(e: &lost::Env, c: &Core, id: &str) {
    let (x, t) = saved(c, id);
    let orders = e.srv.all(PLACE);
    let market: Vec<_> = orders.iter().filter(|o| o.contains(MARKET)).collect();
    assert_eq!(market.len(), 1, "{orders:#?}\n{t}");
    assert!(market[0].contains("\"qty\":\"2819\""), "{}", market[0]);
    let limit: Vec<_> = orders.iter().filter(|o| o.contains(LIMIT)).collect();
    assert_eq!(limit.len(), 2, "{orders:#?}\n{t}");
    assert!(limit[0].contains("\"qty\":\"5000\"") && limit[1].contains("\"qty\":\"2181\""), "{limit:#?}");
    assert_eq!((x.sells.len(), x.sells[0].filled_qty, x.qty), (1, d("2819"), d("2181")), "{t}");
    assert_eq!(x.proceeds.round_dp(4), d("5323.9"), "{t}");
    assert_eq!(x.step, Step::WaitingHuman, "{t}");
}

#[test]
fn automatic_sale_sells_up_to_the_market_maximum_once() {
    big(async {
        let (e, c) = stand("core-auto").await;
        // Остаток идёт в режим застрявшей монеты «Порог убытка» и снова продаётся лимитным.
        for (k, v) in [("stuck.mode", json!("loss_limit")), ("stuck.max_loss_pct", json!("5"))] {
            e.settings.set(k, Scope::Global, Some(v), "тест").await.unwrap();
        }
        arb::core::sell::sell_or_stuck(&c, deal("d1", "bybit", "CAKE", "5000", "0")).await;
        check(&e, &c, "d1");
    });
}

#[test]
fn sell_now_button_sells_up_to_the_market_maximum_once() {
    big(async {
        let (e, c) = stand("core-button").await;
        let run = arb::core::sell::market(&c, deal("d2", "bybit", "CAKE", "5000", "1000000"), arb::core::sell::BUTTON);
        arb::core::risk_count::manual(run).await;
        check(&e, &c, "d2");
    });
}
