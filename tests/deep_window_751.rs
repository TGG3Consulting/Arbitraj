//! Файл: tests/deep_window_751.rs
//! Что делает: решение 751 — сколько раз бот спрашивает самый полный стакан: ступени биржи помнятся, дорогая ступень вне «Перегона»
//! редкая, после сбоя — окно, кнопка обходит его, паузу после 429 — нет. Стенд — tests/deod_661_common, строки — запись WKC.
//! Кто вызывает: cargo test.
mod deod_661_common;
mod wkc_751;

use arb::core::risk_count::manual;
use arb::gateway::errors::ErrorCode;
use deod_661_common::*;
use serde_json::json;
use wkc_751::*;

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
    });
}

/// О4: «Ожидание» и «Порог убытка» котируют на каждый тик без срока — дорогая ступень не чаще окна сбоя; в «Перегоне» — как обычно.
#[test]
fn the_dear_step_is_rare_outside_the_relay() {
    big(async {
        for (mode, more) in [("wait", 0), ("loss_limit", 0), ("relay", 1)] {
            let s = wkc(&format!("dear-{mode}"), 20, &[60, 1000]).await;
            s.set("venue.book_stale_ms", Some("bingx"), json!(150)).await;
            s.set("exec.rest_book_retry_ms", Some("bingx"), json!(60000)).await;
            s.set("stuck.mode", None, json!(mode)).await;
            // Не хватает и в самом полном (284 строки < 1000 — весь стакан).
            let huge = "90000000000000";
            value(&s, huge).await.unwrap_err();
            assert_eq!(s.bingx.0.deep.asked(), [60, 1000], "{mode}");
            // Рынок ниже: лишний запрос дорогой ступени монет не прибавит.
            cheaper(&s, "0.99");
            value(&s, huge).await.unwrap_err();
            assert_eq!(s.bingx.0.deep.asked().len(), 2 + more, "{mode}");
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            value(&s, huge).await.unwrap_err();
            assert_eq!(s.bingx.0.deep.asked().len(), 2 + 2 * more, "{mode}");
        }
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
