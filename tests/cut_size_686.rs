//! Файл: tests/cut_size_686.rs
//! Что проверяет: проверка механизма, составлено по документации — решение 686, настоящие адаптеры Poloniex и CoinEx: отказ
//! «уменьшите объём» у лимитной продажи делит ордер пополам до первой принятой части; предел — stuck.unsent_retries_max,
//! пол — минимум пары; без отказа, у покупки, другого кода и рыночной продажи — ровно один прежний ордер.
//! Кто вызывает: cargo test. От чего зависит: tests/cut_686_common, tests/common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod cut_686_common;

use arb::core::types::{Side, TradeStatus};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::notify::reason::human;
use arb::venues::{coinex, poloniex};
use cut_686_common::*;
use serde_json::json;

fn polo(status: u16, code: &str, op: poloniex::errors::Op) -> GatewayError {
    poloniex::errors::from_code(status, code, "x", op, &json!({"code": code.parse::<i64>().unwrap()}).to_string())
}

fn coin(code: &str, op: coinex::errors::Op) -> GatewayError {
    coinex::errors::from_code(code, "x", op, &json!({"code": code.parse::<i64>().unwrap()}).to_string())
}

/// Делятся только коды с дословным советом уменьшить объём.
#[test]
fn only_the_documented_codes_ask_for_less() {
    use coinex::errors::{Op as C, cut_size as c};
    use poloniex::errors::{Op as P, cut_size as p};
    assert!(p(&polo(400, "21356", P::Trade)));
    for code in ["21349", "21360", "21310", "21311", "21709", "21350"] {
        assert!(!p(&polo(400, code, P::Trade)), "{code}");
    }
    assert!(!p(&polo(429, "21356", P::Trade)) && !p(&polo(500, "21356", P::Trade)), "лимит запросов и сбой биржи");
    assert!(!p(&polo(400, "21356", P::Withdraw)) && !p(&polo(400, "21356", P::Other)), "не ордер");
    for code in ["3612", "3614", "3627", "3628", "3629", "3634", "3635"] {
        assert!(c(&coin(code, C::Trade)), "{code}");
        assert!(!c(&coin(code, C::Withdraw)), "{code}");
    }
    for code in ["3606", "3613", "3615", "3616", "3617", "3618", "3620", "3621", "3632", "3633", "3109", "3127", "4213"] {
        assert!(!c(&coin(code, C::Trade)), "{code}");
    }
    let local = GatewayError::new(ErrorCode::OrderRejected, None, "Poloniex, код 21356: x");
    assert!(!p(&local) && !c(&local), "без ответа биржи — местный отказ");
}

/// Отказ → половина принята: два ордера, факт части, исходное количество в запросе.
#[tokio::test]
async fn half_is_sold_after_the_refusal() {
    for v in BOTH {
        let e = env("half", v, "ioc", Some(3)).await;
        e.srv.on(place(v), too_big(v));
        fills(&e, v, "500", "500");
        let r = venue(&e, v).trade(ask(v, Side::Sell, "1000")).await.unwrap();
        assert_eq!(sent(&e, v), ["1000", "500"], "{v}");
        assert_eq!((r.status, r.filled_qty, r.avg_price), (TradeStatus::Filled, d("500"), d("0.5")), "{v}");
        assert_eq!((r.request.qty, r.venue_ref.as_str()), (d("1000"), "500"), "{v}");
        let b = bodies(&e, v);
        assert_eq!(b[0]["price"], b[1]["price"], "{v}: цена та же");
        if v == "poloniex" {
            assert_ne!(own_id(v, &b[0]), own_id(v, &b[1]), "у каждой постановки свой ID");
        }
        for x in &b {
            assert_eq!(x["side"].as_str().unwrap().to_lowercase(), "sell", "{v}");
            let kind = if v == "poloniex" { "LIMIT" } else { "ioc" };
            assert_eq!(x["type"], kind, "{v}: лимитный, как раньше");
        }
        let n = notes(&e).await;
        assert_eq!(n.len(), 1, "{v}: {n:#?}");
        assert!(n[0].contains("просили 1000, принято 500, исполнено 500"), "{n:#?}");
    }
}

/// Все отказы: N + 1 ордер, каждый вдвое меньше; ошибка — отказ биржи с пояснением.
#[tokio::test]
async fn refusals_stop_at_the_limit() {
    for v in BOTH {
        let e = env("limit", v, "ioc", Some(2)).await;
        e.srv.on(place(v), too_big(v));
        let x = venue(&e, v).trade(ask(v, Side::Sell, "1000")).await.unwrap_err();
        assert_eq!(sent(&e, v), ["1000", "500", "250"], "{v}");
        assert_eq!(x.code, ErrorCode::OrderRejected, "{v}");
        assert!(x.raw.is_some() && x.message.starts_with("просили 1000, уменьшали 2 раз, до 250: "), "{}", x.message);
        assert!(human(&x.message).text.contains("уменьшали 2 раз, до 250"), "человек видит, что делили: {}", x.message);
        assert_eq!(notes(&e).await.len(), 1, "{v}");
    }
}

/// Предел 0 или не задан — деления нет, ошибка прежняя слово в слово.
#[tokio::test]
async fn no_limit_means_no_cut() {
    for v in BOTH {
        for (name, max) in [("zero", Some(0)), ("unset", None)] {
            let e = env(name, v, "ioc", max).await;
            e.srv.on(place(v), too_big(v));
            let x = venue(&e, v).trade(ask(v, Side::Sell, "1000")).await.unwrap_err();
            assert_eq!((sent(&e, v).len(), x.code), (1, ErrorCode::OrderRejected), "{v} {name}");
            assert!(!x.message.contains("просили") && notes(&e).await.is_empty(), "{v} {name}: {}", x.message);
        }
    }
}

/// Минимум пары останавливает раньше предела; количество — вниз до шага.
#[tokio::test]
async fn the_pair_minimum_is_the_floor() {
    for v in BOTH {
        let e = env("floor", v, "ioc", Some(9)).await;
        e.srv.on(place(v), too_big(v));
        // 5,1 → 2,55 → 2,5 → 1,25 → 1,2 → 0,6: меньше минимума 1 — ордера нет.
        let mut req = ask(v, Side::Sell, "5.1");
        req.worst_price = arb::core::types::OwnPx::for_test(d("2"));
        let x = venue(&e, v).trade(req).await.unwrap_err();
        assert_eq!(sent(&e, v), ["5.1", "2.5", "1.2"], "{v}");
        assert_eq!(x.code, ErrorCode::OrderRejected, "{v}");
        assert!(x.raw.is_some(), "{v}: возвращён отказ биржи, а не местный");
        assert!(x.message.contains("просили 5.1, уменьшали до 0.6 — меньше минимума"), "{}", x.message);
        let code = if v == "poloniex" { "21356" } else { "3627" };
        assert!(x.message.contains(code), "{}", x.message);
    }
}

/// Покупка, другой код и рыночная продажа — один ордер, ошибка без пояснений.
#[tokio::test]
async fn buy_other_code_and_market_sale_are_not_cut() {
    for v in BOTH {
        let e = env("same", v, "ioc", Some(3)).await;
        let x = venue(&e, v);
        e.srv.on(place(v), too_big(v));
        let buy = x.trade(ask(v, Side::Buy, "1000")).await.unwrap_err();
        let market = x.trade_market_sell(ask(v, Side::Sell, "1000")).await.unwrap_err();
        assert_eq!(sent(&e, v).len(), 2, "{v}: по одному ордеру");
        let other = if v == "poloniex" { 21349 } else { 3620 };
        e.srv.on(place(v), refuse(v, other, "x"));
        let other = x.trade(ask(v, Side::Sell, "1000")).await.unwrap_err();
        assert_eq!(sent(&e, v), ["1000", "1000", "1000"], "{v}");
        let kind = bodies(&e, v)[1]["type"].as_str().unwrap().to_lowercase();
        assert_eq!(kind, "market", "{v}");
        for y in [buy, market, other] {
            assert_eq!(y.code, ErrorCode::OrderRejected, "{v}: {}", y.message);
            assert!(!y.message.contains("просили"), "{v}: {}", y.message);
        }
        assert!(notes(&e).await.is_empty(), "{v}");
    }
}

/// Рыночная продажа с кодами задания: 21356 и 3614 — ровно один ордер и отказ (Б1).
#[tokio::test]
async fn market_sale_is_one_order() {
    for (v, code) in [("poloniex", 21356), ("coinex", 3614)] {
        let e = env("market", v, "ioc", Some(3)).await;
        e.srv.on(place(v), refuse(v, code, "Please reduce the amount."));
        let x = venue(&e, v).trade_market_sell(ask(v, Side::Sell, "1000")).await.unwrap_err();
        assert_eq!((sent(&e, v).len(), x.code), (1, ErrorCode::OrderRejected), "{v}: {}", x.message);
    }
}

/// Обычная продажа: один ордер, прежние поля тела, ни одного лишнего запроса.
#[tokio::test]
async fn a_plain_sale_is_unchanged() {
    for v in BOTH {
        let e = env("plain", v, "ioc", Some(3)).await;
        fills(&e, v, "1000", "1000");
        let r = venue(&e, v).trade(ask(v, Side::Sell, "1000")).await.unwrap();
        assert_eq!((r.status, r.filled_qty, r.request.qty), (TradeStatus::Filled, d("1000"), d("1000")), "{v}");
        let mut b = bodies(&e, v).remove(0);
        let (id, want) = if v == "poloniex" {
            let want = json!({"symbol": "FAR_USDT", "side": "SELL", "type": "LIMIT", "timeInForce": "IOC", "price": "0.5",
                              "quantity": "1000", "allowBorrow": false});
            ("clientOrderId", want)
        } else {
            let want = json!({"market": "FARUSDT", "market_type": "SPOT", "side": "sell", "type": "ioc", "amount": "1000",
                              "price": "0.5"});
            ("client_id", want)
        };
        assert!(b.as_object_mut().unwrap().remove(id).is_some(), "{v}");
        assert_eq!(b, want, "{v}");
        // Справочник, ордер, его состояние; у Poloniex ещё сделки (комиссия).
        assert_eq!(e.srv.hits(""), if v == "poloniex" { 4 } else { 3 }, "{v}: {:#?}", e.srv.all(""));
        assert!(notes(&e).await.is_empty(), "{v}");
    }
}
