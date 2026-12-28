//! Файл: tests/deep_stream_751.rs
//! Что делает: решение 751 — память самого полного стакана рядом с живым потоком: рынок просел — снимок не берётся; ответ, ушедший
//! до нашего ордера, не берётся; ступени биржи помнятся; окна сбоя и «Ожидания»; кнопка обходит окно, кроме 429; где глубже
//! нечем — ни запроса, ни «убытка 45 %». Стенд — tests/deod_661_common, строки — запись WKC на MEXC 28.12.2026.
//! Кто вызывает: cargo test.
mod deod_661_common;
mod wkc_751;

use std::sync::atomic::Ordering;

use arb::core::risk_count::manual;
use arb::core::trade_ops;
use arb::core::types::Side;
use arb::gateway::errors::ErrorCode;
use deod_661_common::*;
use rust_decimal::Decimal;
use serde_json::json;
use wkc_751::*;

/// Б1: верх просел, но лучшая цена ещё выше крайней нужной — старый снимок не годен, один новый запрос.
#[test]
fn a_fallen_top_makes_the_snapshot_useless() {
    big(async {
        let s = wkc("fall", 20, &[1000]).await;
        let first = value(&s, ALL).await.unwrap();
        // Тот же рынок, новые кадры потока: снимок годен.
        for _ in 0..20 {
            assert_eq!(value(&s, ALL).await.unwrap(), first);
        }
        assert_eq!(s.bingx.0.deep.asked(), [1000]);
        // Верх ниже на 5 %: 4,862e-8 → 4,619e-8, крайняя нужная по снимку — 4,480e-8.
        cheaper(&s, "0.95");
        let second = value(&s, ALL).await.unwrap();
        assert_eq!(s.bingx.0.deep.asked(), [1000, 1000]);
        assert!(second.0 < first.0 * d("0.96"), "{second:?} против {first:?}");
        // Просел ещё раз в том же окне: запросов больше нет, старому снимку не верим — обычный стакан, глубины нет.
        cheaper(&s, "0.95");
        for _ in 0..50 {
            assert!(value(&s, ALL).await.unwrap_err().contains("глубины хватает на"));
        }
        assert_eq!(s.bingx.0.deep.asked().len(), 2);
        // Человеку окно не мешает.
        manual(value(&s, ALL)).await.unwrap();
        assert_eq!(s.bingx.0.deep.asked().len(), 3);
    });
}

/// Б3: запрос ушёл до нашего ордера, ответ пришёл после — в нём съеденные нами строки: не берётся и не запоминается.
#[test]
fn a_reply_older_than_our_order_is_dropped() {
    big(async {
        let s = wkc("race", 20, &[1000]).await;
        let deep = &s.bingx.0.deep;
        deep.hold.store(true, Ordering::SeqCst);
        let ask = async { value(&s, ALL).await.unwrap() };
        let order = async {
            while deep.asked().is_empty() {
                tokio::task::yield_now().await;
            }
            let q = d("5000000000");
            let sold = trade_ops::trade(&s.core, "751-OTHER", &v("bingx"), &asset(), Side::Sell, q, None, d("0.00000004"), None, None, None).await;
            assert_eq!(sold.unwrap().filled_qty, q);
            deep.hold.store(false, Ordering::SeqCst);
            deep.go.notify_one();
        };
        let (got, ()) = tokio::join!(ask, order);
        assert_eq!(deep.asked(), [1000, 1000], "после ордера стакан спрошен заново");
        // Выручка — по стакану без проданных строк, и память — тоже.
        let clean = s.bingx.full(&asset(), Side::Sell).price(d(ALL));
        assert_eq!(got.1, clean.avg_price);
        assert_eq!(value(&s, ALL).await.unwrap(), got);
        assert_eq!(deep.asked().len(), 2);
    });
}

/// О1: ступени по весу. Первой мало — сразу вторая; дальше со второй, пока её строки нужны; хватает первой — снова первая.
#[test]
fn steps_are_remembered() {
    big(async {
        let s = wkc("steps", 20, &[60, 1000]).await;
        s.set("venue.book_stale_ms", Some("bingx"), json!(150)).await;
        let far = "45000000000";
        value(&s, far).await.unwrap();
        assert_eq!(s.bingx.0.deep.asked(), [60, 1000]);
        let next = async || tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        next().await;
        value(&s, far).await.unwrap();
        assert_eq!(s.bingx.0.deep.asked(), [60, 1000, 1000], "с первой ступени заново не начинаем");
        next().await;
        value(&s, ALL).await.unwrap();
        next().await;
        value(&s, ALL).await.unwrap();
        assert_eq!(s.bingx.0.deep.asked()[3..], [1000, 60]);
        // «Ожидание»: котировка на каждый тик — дорогая ступень не чаще окна сбоя.
        s.set("exec.rest_book_retry_ms", Some("bingx"), json!(60000)).await;
        s.set("stuck.mode", None, json!("wait")).await;
        next().await;
        value(&s, far).await.unwrap();
        let n = s.bingx.0.deep.asked().len();
        next().await;
        value(&s, far).await.unwrap_err();
        assert_eq!(s.bingx.0.deep.asked().len(), n);
    });
}

/// О2, О6: после отказа — окно; нажатие человека его обходит, паузу после 429 — нет. Чужую монету отказ не трогает.
#[test]
fn refusal_window_and_the_button() {
    big(async {
        for (code, more) in [(ErrorCode::Unreachable, 1), (ErrorCode::RateLimited, 0)] {
            let s = wkc(&format!("no-{code:?}"), 20, &[1000]).await;
            s.set("exec.rest_book_retry_ms", Some("bingx"), json!(60000)).await;
            *s.bingx.0.deep.refuse.lock().unwrap() = Some(code);
            for _ in 0..100 {
                value(&s, ALL).await.unwrap_err();
            }
            assert_eq!(s.bingx.0.deep.asked().len(), 1);
            *s.bingx.0.deep.refuse.lock().unwrap() = None;
            let got = manual(value(&s, ALL)).await;
            assert_eq!(s.bingx.0.deep.asked().len(), 1 + more, "{code:?}");
            assert_eq!(got.is_ok(), more == 1, "{code:?}");
            // Продажа, которой хватает обычного стакана, идёт как всегда.
            value(&s, "9000000000").await.unwrap();
        }
    });
}

/// Сигнал, выбор «довезти / продать на A» и биржа, где глубже нечем (Kraken, Bybit, OKX …), — ни одного запроса.
#[test]
fn no_request_where_it_is_not_for_a_sale() {
    big(async {
        let s = wkc("calc", 20, &[1000]).await;
        arb::gateway::patience::calc_scope(value(&s, ALL)).await.unwrap_err();
        arb::core::deep_book::off(value(&s, ALL)).await.unwrap_err();
        value(&s, "9000000000").await.unwrap();
        assert!(s.bingx.0.deep.asked().is_empty());
        let s = wkc("none", 20, &[]).await;
        let e = value(&s, ALL).await.unwrap_err();
        assert!(e.contains("биржа показывает 20 строк") && e.contains("остальное неизвестно"), "{e}");
        assert!(s.bingx.0.deep.asked().is_empty());
        // Обычный снимок REST короче запрошенного — стакан весь, спрашивать нечего (gateway/deep_book.rs — тест правила).
        assert_eq!(s.bingx.0.deep.deeper(5, true), arb::gateway::deep_book::Deeper::Whole);
    });
}

/// Решение 682: у цели стакан берётся сразу на соседа и на нас.
#[test]
fn neighbours_share_the_full_book() {
    big(async {
        let s = stand("751-near", level("0.00000001", "1000000")).await;
        s.units_known();
        *s.polo.0.bids.lock().unwrap() = rows();
        s.polo.0.deep.set(20, &[1000]);
        neighbour(&s, "10000000000");
        let (got, part) = arb::core::relay_part_target::parts(&s.core, &wkc_deal("751-N1"), &v("poloniex"), &asset(), None, None).await;
        assert!(part.is_none());
        let walk = |q: Decimal| arb::gateway::frozen::walk(&rows(), q).1;
        let (off, mine) = (d("10000000000"), d(ALL) - d("33"));
        assert_eq!(got.unwrap().proceeds.round_dp(6), (walk(off + mine) - walk(off)).round_dp(6));
        assert_eq!(s.polo.0.deep.asked(), [1000]);
    });
}

/// Часть 528 у цели: не хватило и в самом полном — S по нему (30 строк), а не по 20; «здесь» — на том же количестве.
#[test]
fn target_part_is_counted_by_the_full_book() {
    big(async {
        let s = wkc("target", 20, &[1000]).await;
        s.units_known();
        let all: Vec<_> = rows().into_iter().take(30).collect();
        let depth: Decimal = all.iter().map(|l| l.qty).sum();
        *s.polo.0.bids.lock().unwrap() = all;
        s.polo.0.deep.set(20, &[1000]);
        let (got, part) = arb::core::relay_part_target::parts(&s.core, &wkc_deal("751-T"), &v("poloniex"), &asset(), None, None).await;
        got.unwrap();
        let (n, here) = part.unwrap();
        assert_eq!(n, depth);
        assert_eq!(s.polo.0.deep.asked(), [1000]);
        // «Здесь» на S тоже не помещается в 20 строк — по самому полному стакану bingx.
        let sum = arb::gateway::frozen::walk(&rows(), depth).1;
        assert_eq!(here.round_dp(6), (sum * d("0.999")).round_dp(6));
    });
}
