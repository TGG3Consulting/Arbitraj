//! Файл: tests/cut_size_edges_686.rs
//! Что проверяет: проверка механизма, составлено по документации — решение 686, что бывает с УМЕНЬШЕННЫМ ордером: отказ по
//! цене (рыночного на весь объём не будет), потерянный ответ (ищут количество части), лимит запросов, FOK, частичное
//! исполнение, пометка в журнале запросов сделки.
//! Кто вызывает: cargo test. От чего зависит: tests/cut_686_common, tests/common/lost_reply_619.rs.

#[path = "common/lost_reply_619.rs"]
mod lost;
mod cut_686_common;

use arb::core::types::{Side, TradeStatus};
use arb::gateway::errors::ErrorCode;
use arb::gateway::step_meter::{self, Rec};
use cut_686_common::*;
use serde_json::json;

/// Б2: половина отклонена ценой — OrderRejected, а не PriceOutOfRange; без деления код цены прежний.
#[tokio::test]
async fn price_refusal_of_a_part_is_a_plain_refusal() {
    for (v, codes) in [("poloniex", vec![21310, 21311]), ("coinex", vec![3606, 3615, 3632])] {
        for code in codes {
            let e = env(&format!("price-{code}"), v, "ioc", Some(3)).await;
            e.srv.on(place(v), refuse(v, code, "price"));
            let x = venue(&e, v);
            let whole = x.trade(ask(v, Side::Sell, "1000")).await.unwrap_err();
            assert_eq!((whole.code, sent(&e, v).len()), (ErrorCode::PriceOutOfRange, 1), "{v}: без деления — как раньше");
            e.srv.on_has(place(v), &has(v, "1000"), too_big(v));
            let part = x.trade(ask(v, Side::Sell, "1000")).await.unwrap_err();
            assert_eq!(sent(&e, v)[1..], ["1000", "500"], "{v} {code}");
            assert_eq!(part.code, ErrorCode::OrderRejected, "{v} {code}: {}", part.message);
            assert!(part.message.starts_with("просили 1000, уменьшали до 500: "), "{}", part.message);
        }
    }
}

/// Ответ на половину потерян: третьего ордера нет; ищут и называют именно половину.
#[tokio::test]
async fn lost_reply_of_a_part_names_the_part() {
    for v in BOTH {
        let e = env("lost", v, "ioc", Some(3)).await;
        e.srv.on(place(v), too_big(v));
        e.srv.on_has(place(v), &has(v, "500"), None);
        let x = venue(&e, v).trade(ask(v, Side::Sell, "1000")).await.unwrap_err();
        assert_eq!(sent(&e, v), ["1000", "500"], "{v}");
        assert_eq!(x.code, ErrorCode::OutcomeUnknown, "{v}: {}", x.message);
        assert!(x.message.starts_with("просили 1000, отправлено 500: "), "{}", x.message);
        let second = own_id(v, &bodies(&e, v)[1]);
        if v == "poloniex" {
            let p = x.pending.expect("чем найти");
            assert_eq!((p.client_id.as_deref(), p.sent_qty), (Some(second.as_str()), Some(d("500"))));
        } else {
            assert!(x.message.contains(&second), "{}", x.message);
        }
    }
}

/// Первый же ответ потерян — деления нет, ошибка прежняя.
#[tokio::test]
async fn lost_reply_of_the_whole_order_is_not_cut() {
    for v in BOTH {
        let e = env("lost-first", v, "ioc", Some(3)).await;
        e.srv.on(place(v), None);
        let x = venue(&e, v).trade(ask(v, Side::Sell, "1000")).await.unwrap_err();
        assert_eq!((sent(&e, v).len(), x.code), (1, ErrorCode::OutcomeUnknown), "{v}");
        assert!(!x.message.contains("просили"), "{}", x.message);
    }
}

/// Лимит запросов на половине — деление кончилось, ошибка как есть.
#[tokio::test]
async fn rate_limit_ends_the_cut() {
    for v in BOTH {
        let e = env("rate", v, "ioc", Some(3)).await;
        e.srv.on(place(v), too_big(v));
        let limit = if v == "poloniex" { Some((429, json!({}))) } else { refuse(v, 4213, "Rate limit triggered") };
        e.srv.on_has(place(v), &has(v, "500"), limit);
        let x = venue(&e, v).trade(ask(v, Side::Sell, "1000")).await.unwrap_err();
        assert_eq!((sent(&e, v).len(), x.code), (2, ErrorCode::RateLimited), "{v}: {}", x.message);
        assert!(!x.message.contains("просили"), "{}", x.message);
    }
}

/// Половина исполнена частично; FOK-половина снята с нулём — факт как у обычного ордера, третьего ордера нет.
#[tokio::test]
async fn partial_and_fok_parts_are_plain_results() {
    for v in BOTH {
        for (tif, filled, want) in [("ioc", "200", TradeStatus::PartiallyFilled), ("fok", "0", TradeStatus::NotFilled)] {
            let e = env(&format!("part-{tif}"), v, tif, Some(3)).await;
            e.srv.on(place(v), too_big(v));
            fills(&e, v, "500", filled);
            let r = venue(&e, v).trade(ask(v, Side::Sell, "1000")).await.unwrap();
            assert_eq!(sent(&e, v), ["1000", "500"], "{v} {tif}");
            assert_eq!((r.status, r.filled_qty, r.request.qty), (want, d(filled), d("1000")), "{v} {tif}");
            let field = if v == "poloniex" { "timeInForce" } else { "type" };
            for b in bodies(&e, v) {
                assert_eq!(b[field].as_str().unwrap().to_lowercase(), tif, "{v}");
            }
        }
    }
}

/// У3: причина деления стоит у отклонённого запроса в журнале запросов шага (из него — хронология сделки).
#[tokio::test]
async fn the_reason_is_in_the_request_trace() {
    for v in BOTH {
        let e = env("trace", v, "ioc", Some(3)).await;
        e.srv.on(place(v), too_big(v));
        fills(&e, v, "250", "250");
        let rec = Rec::new();
        let x = venue(&e, v);
        step_meter::scope(rec.clone(), x.trade(ask(v, Side::Sell, "1000"))).await.unwrap();
        let orders: Vec<_> = rec.take().into_iter().filter(|r| place(v).trim() == r.name).map(|r| r.outcome).collect();
        assert_eq!(orders.len(), 3, "{v}: {orders:#?}");
        let code = if v == "poloniex" { "21356" } else { "3627" };
        assert!(orders[0].contains(code) && orders[0].contains("просили 1000, пробуем 500"), "{orders:#?}");
        assert!(orders[1].contains(code) && orders[1].contains("просили 1000, пробуем 250"), "{orders:#?}");
        assert!(!orders[2].contains("просили"), "{orders:#?}");
    }
}
