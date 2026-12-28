//! Файл: tests/deep_xt_751.rs
//! Что делает: решение 751 — самый полный стакан XT идёт в общем темпе снимков «10/s/ip» (venues/xt/snapshots.rs turn) и ждёт только
//! первого из очереди снимков потока, а не всю очередь: 429 остановил бы весь спот XT, с ордерами.
//! Кто вызывает: cargo test.
mod deep_751_common;

use arb::venues::xt::snapshots;
use deep_751_common::*;
use serde_json::json;

#[test]
fn sale_does_not_wait_for_the_snapshot_queue() {
    big(async {
        let s = stand("queue", bids()).await;
        s.set_xt("venue.depth_snapshot_per_sec", json!(10)).await;
        s.set_xt("venue.depth_snapshot_limit", json!(500)).await;
        let (tx, mut rx) = tokio::sync::mpsc::channel(64);
        for _ in 0..20 {
            snapshots::request(&s.xt, "wkc_usdt".into(), None, tx.clone());
        }
        tokio::time::sleep(std::time::Duration::from_millis(30)).await;
        let t = std::time::Instant::now();
        s.value(Q).await.unwrap();
        // Очередь — на 2 с; место продажи — не дальше двух пауз по 100 мс (с запасом на машину прогона).
        assert!(t.elapsed() < std::time::Duration::from_millis(1000), "{:?}", t.elapsed());
        for _ in 0..20 {
            rx.recv().await.unwrap().1.unwrap();
        }
    });
}
