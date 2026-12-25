//! Файл: tests/ride_pair_order_680.rs
//! Что проверяет: решение 680 — порядок ошибок пары (core/ride_pair.rs). ПРОВЕРКА МЕХАНИЗМА, не рынка: вместо котировок —
//! будущие с управляемым порядком готовности; ошибки — настоящие Fail из costs_quote::classify:
//! 1) при любом порядке готовности together даёт итог и ошибку one_by_one; отказ total — сразу, ошибка ahead ждёт total;
//! 2) total отказал с первого опроса — ahead не начат; подряд ahead не начинается при любом отказе total;
//! 3) размер будущего together от размера котировки не зависит;
//! 4) сторож текста: в ride_pair.rs нет spawn и try_join.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{ride_pair, costs_quote}, tokio.

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use tokio::sync::oneshot;

use arb::core::costs_quote::classify;
use arb::core::ride_pair::{one_by_one, together};
use arb::core::size::Fail;
use arb::core::types::VenueId;
use arb::gateway::errors::{ErrorCode, GatewayError};

/// Настоящая ошибка котировки: NoRoute — TooLarge, прочее — Stop.
fn fail(code: ErrorCode, text: &str) -> Fail {
    classify("bsc_dex", &GatewayError::new(code, Some(VenueId("bsc_dex".into())), text))
}

/// Даёт другой задаче дойти до ожидания (рантайм теста — один поток).
async fn settle() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
}

#[tokio::test]
async fn errors_come_out_as_in_sequence() {
    let totals = [Ok(1), Err(fail(ErrorCode::NoRoute, "total")), Err(fail(ErrorCode::StaleData, "total"))];
    let aheads = [Ok(2), Err(fail(ErrorCode::NoRoute, "ahead")), Err(fail(ErrorCode::StaleData, "ahead"))];
    for total in &totals {
        for ahead in &aheads {
            let want = one_by_one(std::future::ready(total.clone()), std::future::ready(ahead.clone())).await;
            for ahead_first in [false, true] {
                let (send_t, t) = oneshot::channel();
                let (send_a, a) = oneshot::channel();
                let job = tokio::spawn(together(
                    Box::pin(async move { t.await.expect("total") }),
                    Box::pin(async move { a.await.expect("ahead") }),
                ));
                settle().await;
                if ahead_first {
                    send_a.send(ahead.clone()).expect("ahead ждёт");
                    settle().await;
                    assert!(!job.is_finished(), "итог ahead обогнал total: {ahead:?}");
                    send_t.send(total.clone()).expect("total ждёт");
                } else {
                    send_t.send(total.clone()).expect("total ждёт");
                    settle().await;
                    assert_eq!(job.is_finished(), total.is_err(), "отказ total — сразу, удача ждёт ahead");
                    // total отказал — ahead уже брошен, получателя нет.
                    assert_eq!(send_a.send(ahead.clone()).is_err(), total.is_err());
                }
                assert_eq!(job.await.unwrap(), want, "ahead первым: {ahead_first}");
            }
        }
    }
}

#[tokio::test]
async fn ahead_is_not_started_after_a_ready_refusal() {
    let polls = Arc::new(AtomicU32::new(0));
    let ahead = |n: Arc<AtomicU32>| {
        Box::pin(async move {
            n.fetch_add(1, Ordering::Relaxed);
            Ok::<u32, Fail>(2)
        })
    };
    let refused = || std::future::ready(Err::<u32, Fail>(fail(ErrorCode::NoRoute, "total")));
    assert!(together(refused(), ahead(polls.clone())).await.is_err());
    assert_eq!(polls.load(Ordering::Relaxed), 0, "together: total отказал сразу");
    // Подряд ahead не начинается, даже когда отказ total пришёл не сразу.
    let late = async {
        settle().await;
        refused().await
    };
    assert!(one_by_one(late, ahead(polls.clone())).await.is_err());
    assert_eq!(polls.load(Ordering::Relaxed), 0, "one_by_one");
    assert_eq!(one_by_one(std::future::ready(Ok(1)), ahead(polls.clone())).await, Ok((1, 2)));
    assert_eq!(polls.load(Ordering::Relaxed), 1);
}

#[test]
fn future_does_not_grow_with_the_quote() {
    async fn quote<const N: usize>() -> Result<u32, Fail> {
        let held = [1u8; N];
        tokio::task::yield_now().await;
        Ok(held.iter().map(|x| u32::from(*x)).sum())
    }
    let size = |x: usize, y: usize| assert_eq!(x, y, "котировки лежат в куче");
    size(
        size_of_val(&together(Box::pin(quote::<1>()), Box::pin(quote::<1>()))),
        size_of_val(&together(Box::pin(quote::<65_536>()), Box::pin(quote::<65_536>()))),
    );
}

#[test]
fn pair_stays_on_the_same_task() {
    let code: String = include_str!("../src/core/ride_pair.rs").lines().filter(|l| !l.trim_start().starts_with("//")).collect();
    for word in ["spawn", "try_join"] {
        assert!(!code.contains(word), "ride_pair.rs: {word} — потеря признаков задачи или порядка ошибок");
    }
}
