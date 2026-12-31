//! Файл: tests/limits_binance_662.rs
//! Что проверяет: решение 662, Binance. ВСЕ ОТВЕТЫ СОСТАВЛЕНЫ ПО ФОРМАТУ официальной документации (rest-api.md, enums.md,
//! filters.md, faqs/price_range_execution_rules.md) — живых записей нет:
//! - продажа истекла по правилу PRICE_RANGE без исполнения — «не исполнился» с причиной; тексты LIMIT и MARKET разные; часть
//!   исполнена — частичный итог; покупка — как раньше; выяснение исхода — итог, а не ошибка;
//! - на живом ядре: LIMIT снят по PRICE_RANGE — рыночного ордера нет; LIMIT отклонён по PERCENT_PRICE, MARKET снят по
//!   PRICE_RANGE — рыночный ровно один, дальше человек; при заданном stuck.unsent_retries_max — повторы лимитным, раз по
//!   порогу, затем человек, рыночного нет.
//!
//! Правила исполнения и кнопки — tests/limits_exec_rules_662.rs.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/limits_662_common, tests/common/lost_reply_619.rs, arb::venues::binance.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod limits_662_common;

use std::sync::Arc;

use arb::core::deal::Step;
use arb::core::types::{Side, TradeResult, TradeStatus};
use arb::gateway::contract::Venue;
use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::gateway::pending::PendingRef;
use arb::settings::value::Scope;
use arb::venues::binance::{Binance, ctx::Ctx, order_rules::Prepared, resolve, trade};
use limits_662_common::*;
use serde_json::{Value, json};

const RANGE: &str = "EXECUTION_RULE_PRICE_RANGE_EXCEEDED";
const PLACE: &str = "POST /api/v3/order?";
const KEYS: [(&str, &str); 2] = [("binance.api_key", "k"), ("binance.api_secret", "s")];

async fn env(test: &str) -> lost::Env {
    lost::env(test, "binance", &KEYS, &binance_settings()).await
}

fn ctx(e: &lost::Env) -> Ctx {
    crate::ctx_619!(binance, e, taps)
}

/// Ордер на 100 FAR с ответом reply — настоящей постановкой адаптера.
async fn place(e: &lost::Env, side: Side, kind: &str, reply: Value) -> GatewayResult<TradeResult> {
    e.srv.on(PLACE, Some((200, reply)));
    let p = Prepared {
        symbol: FAR.into(),
        qty: d("100"),
        price: d("0.5"),
        client_id: "s1".into(),
        params: vec![("symbol", FAR.into()), ("type", kind.into())],
    };
    trade::trade(&ctx(e), &Default::default(), req("binance", "FAR", side, "100", "0.5"), Some(p)).await
}

#[tokio::test]
async fn price_range_without_fill_is_not_filled_with_the_reason() {
    let e = env("cut").await;
    let r = place(&e, Side::Sell, "LIMIT", far_order("LIMIT", "100", "0", RANGE)).await.unwrap_err();
    assert_eq!(r.code, ErrorCode::OrderNotFilled);
    assert!(r.message.contains(RANGE) && r.message.contains("рыночный ордер под то же правило не отправляем"), "{}", r.message);
    assert!(r.raw.is_some() && r.pending.is_none(), "ответ приложен, искать нечего");
    // О-2: рыночный ордер уже отправлен — его текст этого не отрицает.
    let r = place(&e, Side::Sell, "MARKET", far_order("MARKET", "100", "0", RANGE)).await.unwrap_err();
    assert_eq!(r.code, ErrorCode::OrderNotFilled);
    assert!(r.message.contains("рыночный ордер 77 истёк") && !r.message.contains("не отправляем"), "{}", r.message);
    assert_eq!(e.srv.hits("GET "), 0, "ответ окончательный — ни одного лишнего запроса");
}

#[tokio::test]
async fn partial_fill_other_reason_and_buy_stay_as_before() {
    let e = env("same").await;
    let r = place(&e, Side::Sell, "LIMIT", far_order("LIMIT", "100", "40", RANGE)).await.unwrap();
    assert_eq!((r.status, r.filled_qty, r.avg_price), (TradeStatus::PartiallyFilled, d("40"), d("0.5")));
    let other = far_order("LIMIT", "100", "0", "UNFILLED_IOC_QUANTITY_EXPIRED");
    assert_eq!(place(&e, Side::Sell, "LIMIT", other).await.unwrap().status, TradeStatus::NotFilled);
    let buy = place(&e, Side::Buy, "LIMIT", far_order("LIMIT", "100", "0", RANGE)).await.unwrap();
    assert_eq!(buy.status, TradeStatus::NotFilled);
}

/// Ответ на ордер потерян, ордер найден по своему ID: снят по PRICE_RANGE — окончательный итог «не исполнился».
#[tokio::test]
async fn lost_reply_resolves_to_a_final_result() {
    let e = env("lost").await;
    let mut found = far_order("LIMIT", "100", "0", RANGE);
    found["time"] = json!(chrono::Utc::now().timestamp_millis());
    e.srv.on("GET /api/v3/order?", Some((200, found)));
    let ask = PendingRef { sent_at_s: Some(chrono::Utc::now().timestamp()), ..PendingRef::order(FAR, "s1", d("100"), &arb::core::types::Cash::Base) };
    let r = resolve::trade(&ctx(&e), req("binance", "FAR", Side::Sell, "100", "0.5"), &ask).await.unwrap().unwrap();
    assert_eq!(r.status, TradeStatus::NotFilled);
}

/// Ядро с Binance: 1000 FAR на счёте, рыночная продажа после отказа по цене включена.
async fn stand(test: &str) -> (lost::Env, arb::core::Core) {
    let e = env(test).await;
    binance_routes(&e, far_info(vec![]), "1000");
    let on = arb::core::sell_range::ON;
    e.settings.set(on, Scope::Global, Some(json!(true)), "тест").await.unwrap();
    let v: Arc<dyn Venue> = Arc::new(Binance::new(ctx(&e)));
    with_fees(&v, "FAR").await;
    let c = core(&e, v).await;
    (e, c)
}

fn sent(e: &lost::Env, kind: &str) -> usize {
    e.srv.all(PLACE).iter().filter(|l| l.contains(&format!("type={kind}&"))).count()
}

#[test]
fn limit_cut_by_price_range_sends_no_market_order() {
    big(async {
        let (e, c) = stand("core-limit").await;
        e.srv.on(PLACE, Some((200, far_order("LIMIT", "1000", "0", RANGE))));
        arb::core::sell::sell_or_stuck(&c, deal("d1", "binance", "FAR", "1000", "0")).await;
        let (x, t) = saved(&c, "d1");
        assert_eq!((sent(&e, "LIMIT"), sent(&e, "MARKET")), (1, 0), "{t}");
        assert!(x.range_market().is_empty(), "отметка рыночного ордера не тратится");
        assert!(t.contains(RANGE), "{t}");
        assert_eq!((x.qty, x.step), (d("1000"), Step::WaitingHuman), "{t}");
    });
}

#[test]
fn percent_price_then_market_cut_is_one_market_order_and_a_human() {
    big(async {
        let (e, c) = stand("core-market").await;
        let refuse = json!({"code": -1013, "msg": "Filter failure: PERCENT_PRICE_BY_SIDE"});
        e.srv.on_has(PLACE, "type=LIMIT&", Some((400, refuse)));
        e.srv.on_has(PLACE, "type=MARKET&", Some((200, far_order("MARKET", "1000", "0", RANGE))));
        arb::core::sell::sell_or_stuck(&c, deal("d2", "binance", "FAR", "1000", "0")).await;
        let (x, t) = saved(&c, "d2");
        assert_eq!(sent(&e, "MARKET"), 1, "{t}");
        assert!(t.contains("рыночный ордер 77 истёк") && !t.contains("не отправляем"), "{t}");
        assert_eq!((x.qty, x.step), (d("1000"), Step::WaitingHuman), "{t}");
    });
}

/// Повторы 182 после PRICE_RANGE: первый ордер, один повтор (stuck.unsent_retries_max = 1), раз по порогу
/// stuck.relay_max_loss_pct (229), затем человек. Рыночного нет ни разу.
#[test]
fn repeats_after_price_range_end_with_a_human_and_no_market_order() {
    big(async {
        let (e, c) = stand("core-repeat").await;
        let set = [
            ("stuck.mode", json!("loss_limit")),
            ("stuck.max_loss_pct", json!("5")),
            ("stuck.relay_max_loss_pct", json!("5")),
            ("stuck.unsent_retries_max", json!(1)),
        ];
        for (k, v) in set {
            e.settings.set(k, Scope::Global, Some(v), "тест").await.unwrap();
        }
        e.srv.on(PLACE, Some((200, far_order("LIMIT", "1000", "0", RANGE))));
        arb::core::sell::sell_or_stuck(&c, deal("d3", "binance", "FAR", "1000", "0")).await;
        let (x, t) = saved(&c, "d3");
        assert_eq!((sent(&e, "LIMIT"), sent(&e, "MARKET")), (3, 0), "{t}");
        assert_eq!((x.qty, x.step), (d("1000"), Step::WaitingHuman), "{t}");
        assert!(t.contains("повторы исчерпаны") && t.contains(RANGE), "{t}");
    });
}
