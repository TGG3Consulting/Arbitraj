//! Файл: tests/core_cut_size_686.rs
//! Что проверяет: проверка механизма, составлено по документации — решение 686 на живом ядре с настоящим адаптером Poloniex:
//! биржа приняла часть — остаток ядро продаёт следующим ордером по свежей котировке до закрытия сделки; остаток не берут —
//! человек, проданное в учёте; хвост меньше минимума — пыль; часть отклонена ценой — рыночного ордера нет; кнопка.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{cut_686_common,limits_662_common}, tests/common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod cut_686_common;
mod limits_662_common;

use arb::core::Core;
use arb::core::deal::{Deal, Step};
use arb::core::sell::{BUTTON, market, sell_or_stuck};
use arb::core::types::VenueId;
use arb::gateway::events::{MarketEvent, SpotPairState};
use arb::settings::value::Scope;
use cut_686_common::{POLO_TEXT, d, env, fills, has, place, refuse, sent, too_big, venue};
use limits_662_common::{big, core, deal, saved, with_fees};
use rust_decimal::Decimal;
use serde_json::{Value, json};

const V: &str = "poloniex";
const BALANCE: &str = "GET /accounts/balances";

fn balance(free: &str) -> Option<(u16, Value)> {
    let far = json!({"currencyId": "1", "currency": "FAR", "available": free, "hold": "0"});
    Some((200, json!([{"accountId": "1", "accountType": "SPOT", "balances": [far]}])))
}

/// Ядро с Poloniex: 1000 FAR на счёте, покупатели по 0,5; рыночная продажа после отказа по цене включена (268).
async fn stand(test: &str) -> (lost::Env, Core) {
    let e = env(&format!("core-{test}"), V, "ioc", Some(3)).await;
    let own = [
        ("venue.fee_cache_s", json!(3600)),
        ("feed.stale_after_ms", json!(30000)),
        ("venue.book_stale_ms", json!(5000)),
        ("venue.ws_url", json!("ws://127.0.0.1:9")),
        ("venue.depth_levels", json!(20)),
        ("venue.ws_subs_per_sec", json!(2)),
        ("venue.ws_symbols_per_conn", json!(100)),
        ("venue.ws_ping_ms", json!(10000)),
        ("venue.ws_silence_ms", json!(20000)),
        ("venue.ws_reconnect_pause_ms", json!(60000)),
    ];
    for (k, x) in own {
        e.settings.set(k, Scope::Venue(V.into()), Some(x), "тест").await.unwrap();
    }
    let all = [
        (arb::core::sell_range::ON, json!(true)),
        ("stuck.mode", json!("loss_limit")),
        ("stuck.max_loss_pct", json!("5")),
    ];
    for (k, x) in all {
        e.settings.set(k, Scope::Global, Some(x), "тест").await.unwrap();
    }
    e.srv.on("GET /feeinfo", Some((200, json!({"trxDiscount": false, "makerRate": "0.001", "takerRate": "0.001"}))));
    let book = json!({"time": 1, "scale": "0.0001", "bids": ["0.5", "100000"], "asks": ["0.51", "100000"], "ts": 1});
    e.srv.on("GET /markets/FAR_USDT/orderBook", Some((200, book)));
    e.srv.on(BALANCE, balance("1000"));
    let v = venue(&e, V);
    with_fees(&v, "FAR").await;
    let c = core(&e, v).await;
    let pair = SpotPairState {
        ticker: "FAR".into(),
        status: 1,
        online: true,
        api_buy: true,
        api_sell: true,
        step_size: d("0.1"),
        min_notional: None,
        max_notional: None,
        min_qty: Some(Decimal::ONE),
        max_qty: None,
        order_block: None,
        price_band: None,
        cash: arb::core::types::Cash::Base,
    };
    let ev = MarketEvent::SpotPairs {
        venue: VenueId(V.into()),
        tickers: vec!["FAR".into()],
        pairs: vec![pair],
        loaded_at: chrono::Utc::now(),
        cut: vec![],
    };
    c.inner.market.write().unwrap().apply(ev);
    e.srv.on(place(V), too_big(V));
    (e, c)
}

/// 1000 FAR на бирже; замер шагов включён — причина деления видна в хронологии.
fn far(id: &str) -> Deal {
    let mut x = deal(id, V, "FAR", "1000", "0");
    x.step_timing = true;
    x
}

fn sold(x: &Deal) -> Decimal {
    x.sells.iter().map(|r| r.filled_qty).sum()
}

fn markets(e: &lost::Env) -> usize {
    e.srv.all(place(V)).iter().filter(|l| l.contains("\"MARKET\"")).count()
}

/// Берут 250: остаток 750 — новым ордером; сделка закрыта, проданное равно исходному.
#[test]
fn the_rest_is_sold_by_the_core() {
    big(async {
        let (e, c) = stand("rest").await;
        fills(&e, V, "250", "250");
        fills(&e, V, "750", "750");
        e.srv.after(place(V), &has(V, "250"), BALANCE, balance("750"));
        e.srv.after(place(V), &has(V, "750"), BALANCE, balance("0"));
        sell_or_stuck(&c, far("d1")).await;
        let (x, t) = saved(&c, "d1");
        assert_eq!(sent(&e, V), ["1000", "500", "250", "750"], "{t}");
        assert_eq!((x.step, x.qty, x.dust, sold(&x)), (Step::Closed, d("0"), d("0"), d("1000")), "{t}");
        assert_eq!(x.sells.iter().map(|r| r.filled_qty).collect::<Vec<_>>(), [d("250"), d("750")], "{t}");
        assert!(t.contains("Продано не всё, остаток 750"), "{t}");
        assert!(t.contains(POLO_TEXT) && t.contains("просили 1000, пробуем 500"), "причина — в хронологии: {t}");
        assert_eq!(markets(&e), 0, "{t}");
    });
}

/// Взяли 500, остаток не берут: до трёх делений остатка и человек; проданное не теряется.
#[test]
fn a_refused_rest_waits_for_a_human() {
    big(async {
        let (e, c) = stand("refused").await;
        fills(&e, V, "500", "500");
        e.srv.after(place(V), &has(V, "500"), BALANCE, balance("500"));
        e.srv.after(place(V), &has(V, "500"), place(V), too_big(V));
        sell_or_stuck(&c, far("d2")).await;
        let (x, t) = saved(&c, "d2");
        assert_eq!(sent(&e, V), ["1000", "500", "500", "250", "125", "62.5"], "{t}");
        assert_eq!((x.step, x.qty, sold(&x)), (Step::WaitingHuman, d("500"), d("500")), "{t}");
        assert!(t.contains("просили 500, уменьшали 3 раз, до 62.5"), "{t}");
        assert_eq!(markets(&e), 0, "{t}");
    });
}

/// Часть исполнена не целиком, хвост меньше минимума пары — пыль, сделка закрыта. Проданное и пыль — исходное количество.
#[test]
fn a_tiny_tail_is_dust() {
    big(async {
        let (e, c) = stand("dust").await;
        fills(&e, V, "500", "499.5");
        fills(&e, V, "500.5", "500");
        e.srv.after(place(V), &has(V, "500"), BALANCE, balance("500.5"));
        e.srv.after(place(V), &has(V, "500.5"), BALANCE, balance("0.5"));
        sell_or_stuck(&c, far("d3")).await;
        let (x, t) = saved(&c, "d3");
        assert_eq!(sent(&e, V), ["1000", "500", "500.5"], "{t}");
        assert_eq!((x.step, x.qty, x.dust, sold(&x)), (Step::Closed, d("0"), d("0.5"), d("999.5")), "{t}");
    });
}

/// Б2: 1000 — «уменьшите объём», 500 — отказ по цене: рыночного на 1000 нет, решает человек.
#[test]
fn a_price_refusal_after_the_cut_sends_no_market_order() {
    big(async {
        let (e, c) = stand("price").await;
        let low = refuse(V, 21311, "Order price must be greater than min price");
        e.srv.on_has(place(V), &has(V, "500"), low.clone());
        sell_or_stuck(&c, far("d4")).await;
        let (x, t) = saved(&c, "d4");
        assert_eq!((sent(&e, V), markets(&e)), (vec!["1000".to_string(), "500".to_string()], 0), "{t}");
        assert_eq!((x.step, x.qty), (Step::WaitingHuman, d("1000")), "{t}");
        assert!(x.range_market().is_empty(), "отметка рыночного не тратится: {t}");
        // Без деления тот же отказ ведёт к рыночному, как раньше (268); он с кодом 21356 не делится (Б1).
        let (e, c) = stand("price-whole").await;
        e.srv.on_has(place(V), "\"LIMIT\"", low);
        sell_or_stuck(&c, far("d5")).await;
        let (x, t) = saved(&c, "d5");
        assert_eq!((sent(&e, V), markets(&e)), (vec!["1000".to_string(); 2], 1), "{t}");
        assert_eq!((x.step, x.qty), (Step::WaitingHuman, d("1000")), "{t}");
    });
}

/// Кнопка «Продать сейчас»: остаток продаётся снова кнопкой, без вопроса о пороге.
#[test]
fn the_button_sells_the_rest_too() {
    big(async {
        let (e, c) = stand("button").await;
        fills(&e, V, "500", "500");
        // Второй такой же ордер (остаток) — тоже принят; баланс к нему — 500.
        e.srv.after(place(V), &has(V, "500"), BALANCE, balance("500"));
        market(&c, far("d6"), BUTTON).await;
        let (x, t) = saved(&c, "d6");
        assert_eq!(sent(&e, V), ["1000", "500", "500"], "{t}");
        assert_eq!((x.step, x.qty, sold(&x)), (Step::Closed, d("0"), d("1000")), "{t}");
    });
}
