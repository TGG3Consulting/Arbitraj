//! Файл: tests/dexdex_follow_start.rs
//! Что делает: решение 570 (этап 2б DEX ↔ DEX; суд С-2б-6, П6) — последователь вселенной, созданный одновременно с
//! раздачей блока рынку, не теряет этот блок. Протокол пачки (pools/session.rs): подписка, затем eth_blockNumber —
//! если номер меньше блока N, логи N придут в подписку. Запись квитанций BNB Chain receipts_2026-10-25 (окно
//! 129702236–129702239): лента раздала блок N−1, затем два потока стартуют вместе (Barrier): один раздаёт блок N
//! (deliver_then_follow), другой создаёт последователя и подписывается. Требование в каждом прогоне: номер
//! последователя ≥ N или логи N пришли в подписку. Число прогонов «номер < N» — в печать.
//! ВАЖНО: тест проверяет СВОЙСТВО, гонку П6 он НЕ воспроизводит. Опасный порядок — последователь включил счёт между
//! чтением признака `on` и замком раздачи — окно в несколько инструкций; в CI 50205486985 напечатано «номер < N — 0,
//! номер ≥ N — 600»: ни разу не случился. Точки паузы в рабочем коде нет и не будет. П6 доказан разбором кода
//! (review-2b, «Перепроверка 5»): номер последователя берётся под тем же замком ленты, что включение счёта
//! (receipts_count.rs set_counting), а deliver_then_follow после раздачи перечитывает `on` и передаёт блок.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/receipts_common (запись), tests/route_common (окружение), tests/follow_order_common
//! (срок ожидания), arb::venues::bsc_dex::node::{receipts, events_lag, receipts_chain}.

mod follow_order_common;
mod receipts_common;
mod route_common;

use std::sync::{Arc, Barrier};
use std::time::Duration;

use serde_json::{Value, json};

use arb::venues::bsc_dex::node::events_lag::EventsLag;
use arb::venues::bsc_dex::node::receipts::Feed;
use arb::venues::bsc_dex::node::receipts_chain::logs_of;
use receipts_common::{load, result};

/// Номер блока лога (hex). Ошибок нет (паника теста — не лог).
fn block_of(raw: &str) -> u64 {
    let v: Value = serde_json::from_str(raw).unwrap();
    u64::from_str_radix(v["blockNumber"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn follower_started_during_delivery_gets_the_block() {
    let rec = load("responses.json");
    let w: Vec<u64> = rec["window"].as_array().unwrap().iter().map(|x| x.as_u64().unwrap()).collect();
    let blocks: Vec<(u64, Vec<Value>)> =
        w.iter().map(|n| (*n, logs_of(result(&rec, &format!("receipts {n}")).as_array().unwrap()))).collect();
    let c = route_common::ctx().await;
    follow_order_common::wait_set(&c).await;
    let (mut before, mut after) = (0, 0);
    for _ in 0..200 {
        for k in 1..blocks.len() {
            let ((prev, plogs), (n, logs)) = (&blocks[k - 1], &blocks[k]);
            assert!(!logs.is_empty(), "в записанном блоке {n} нет логов");
            let feed = Feed::with_lag(EventsLag::default());
            feed.deliver_then_follow(plogs.clone(), *prev);
            let go = Arc::new(Barrier::new(2));
            let (g, f2, c2, rt) = (go.clone(), feed.clone(), c.clone(), tokio::runtime::Handle::current());
            let start = std::thread::spawn(move || {
                let _rt = rt.enter();
                g.wait();
                let f = f2.follower(EventsLag::default(), c2);
                let h = f.open_idle();
                let sub = h.subscribe(&json!(["logs", {}])).unwrap();
                (f, h, sub)
            });
            let (g, f3, l, nn) = (go, feed.clone(), logs.clone(), *n);
            let give = std::thread::spawn(move || {
                g.wait();
                f3.deliver_then_follow(l, nn);
            });
            give.join().unwrap();
            let (_f, h, mut sub) = start.join().unwrap();
            let num = h.request("eth_blockNumber", &json!([])).await.unwrap();
            let num = u64::from_str_radix(num.as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
            if num >= *n {
                after += 1;
                continue;
            }
            before += 1;
            let got = tokio::time::timeout(Duration::from_secs(5), async {
                while let Some(raw) = sub.rx.recv_own().await {
                    if block_of(raw.get()) == *n {
                        return true;
                    }
                }
                false
            })
            .await;
            assert_eq!(got, Ok(true), "последователь начат до блока {n} (номер {num}), а логи блока не пришли — блок потерян");
        }
    }
    // Прямая запись в stderr (eprintln! захватывается тестом) — число порядков видно в журнале CI.
    use std::io::Write;
    let _ = writeln!(std::io::stderr(), "старт последователя при раздаче: номер < N (логи N пришли) — {before}, номер ≥ N — {after}");
}
