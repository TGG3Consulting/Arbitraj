//! Файл: tests/low_gas_busy_641.rs
//! Что проверяет: решение 641 (641-1 … 641-3) — уведомление «мало монеты газа», когда заняты очереди (сцена — tests/low_gas_common):
//! - очередь уведомлений полна, сообщение выброшено — следующий отказ говорит снова;
//! - очередь узла занята — чтение остатка перед отправкой ждёт не дольше http.timeout_ms, сообщение уходит; поиск кошелька по
//!   остатку срока не имеет: сообщение приходит, когда узел дошёл до чтения.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/{low_gas_common, bot_api_613_common}, arb::{notify, settings}.

mod bot_api_613_common;
mod low_gas_common;

use std::time::Duration;

use serde_json::json;

use arb::settings::scope::Scope;
use low_gas_common::start;

#[tokio::test]
async fn a_full_queue_does_not_silence_the_wallet() {
    let b = start("full", "0.005").await;
    b.set("notify.chat_min_interval_ms", Scope::Global, json!(1500)).await;
    b.put(0, "0.004");
    // Первое уходит, второе ждёт темпа и держит единственное место очереди.
    for _ in 0..2 {
        b.core.inner.deps.notify("risk.stop", Some("bsc_dex"), "другое сообщение").await;
        tokio::time::sleep(Duration::from_millis(200)).await;
    }
    b.set("notify.queue_max", Scope::Global, json!(1)).await;
    assert!(b.round(0, "0.004").is_err());
    arb::notify::queue::idle().await;
    b.expect(0, "очередь была полна").await;
    b.set("notify.queue_max", Scope::Global, json!(100)).await;
    b.refuse("0.004", "0.005", "0.0001").await;
    b.expect(1, "потерянное сказано снова").await;
}

#[tokio::test]
async fn a_busy_node_queue_does_not_hold_the_notice() {
    let b = start("node", "0.005").await;
    b.put(0, "0.004");
    b.busy_node(1, 60).await;
    let from = std::time::Instant::now();
    assert!(b.round(0, "0.004").is_err());
    b.expect(1, "очередь узла занята").await;
    assert!(from.elapsed() < Duration::from_secs(4), "{:?}", from.elapsed());
}

#[tokio::test]
async fn a_busy_node_queue_does_not_lose_the_wallet() {
    let b = start("find", "0.005").await;
    // Остаток между запасом и «запас + газ сделки»: сверка о нём молчит, сказать может только отказ.
    b.put(0, "0.005027");
    assert_eq!(b.round(0, "0.005027"), Ok(()));
    b.busy_node(10, 30).await;
    let from = std::time::Instant::now();
    b.refuse("0.005027", "0.005", "0.00009539").await;
    b.expect(1, "поиск кошелька оборван").await;
    assert!(from.elapsed() > Duration::from_secs(1), "сцена: очередь узла не была занята");
}
