//! Файл: tests/core_signal_log.rs
//! Что проверяет: этап 3 полного цикла — журнал сигналов и решений без свёртки.
//! 1) На реально записанных отказах кандидатов (tests/data/cand_rejects_2026-11-16/cases.json — 18 записей журнала
//!    core.candidate_rejected 14–16.11.2026 с Calc в данных): каждое решение через настоящий формат строки
//!    (core/signal_line.rs dir_line) и настоящий поток записи (storage/signal_log.rs) попадает в файл zstd отдельной
//!    строкой — 18 из 18, с направлением, решением «reject», стабильным кодом причины (reject_shape, без чисел) и
//!    итогом расчёта; котировки сторон в строку не входят.
//! 2) Очередь полна: пока поток записи занят, постановка сверх signal_log.queue_max (core/signal_rec.rs offer) не ждёт,
//!    запись теряется и считается (lost_log). Задача, занимающая поток, — замыкание теста (данных рынка в ней нет).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{signal_line, signal_rec, reject_shape}, arb::storage::{signal_log, episode_files},
//! arb::settings::store, tests/data/cand_rejects_2026-11-16. Моков рынка нет.

use std::time::{Duration, Instant};

use arb::core::reject_shape;
use arb::core::signal_line::{self, Dir};
use arb::core::signal_rec;
use arb::core::types::Direction;
use arb::gateway::lost_log::Lost;
use arb::settings::store::Store;
use arb::settings::value::Scope;
use arb::storage::db::Db;
use arb::storage::episode_files;
use arb::storage::journal::Journal;
use arb::storage::signal_log::SignalFiles;
use serde_json::{Value, json};
use tokio::sync::broadcast;

/// Настройки во временной базе и папка журнала. Принимает: имя теста. Возвращает: настройки, журнал, папку.
async fn setup(name: &str) -> (Store, Journal, std::path::PathBuf) {
    let d = std::env::temp_dir().join(format!("arb-signal-log-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    let db = Db::open(&d.join("t.sqlite")).unwrap();
    let (changes, _) = broadcast::channel(64);
    let (jtx, _) = broadcast::channel(64);
    let journal = Journal::new(db.clone(), jtx);
    let s = Store::load(db, changes, journal.clone()).await.unwrap();
    for (n, v) in [
        ("signal_log.rotate_s", 3600),
        ("signal_log.zstd_level", 3),
        ("signal_log.max_mb", 10),
        ("signal_log.keep_days", 1),
    ] {
        s.set(n, Scope::Global, Some(json!(v)), "тест")
            .await
            .unwrap();
    }
    (s, journal, d.join("signal_log"))
}

/// Записанные отказы: (направление, текст причины, данные расчёта).
fn cases() -> Vec<(Direction, String, Value)> {
    let p = format!(
        "{}/tests/data/cand_rejects_2026-11-16/cases.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let all: Value = serde_json::from_str(&std::fs::read_to_string(p).unwrap()).unwrap();
    let mut out = vec![];
    for group in all.as_object().unwrap().values() {
        for c in group.as_array().unwrap() {
            let d: Direction = serde_json::from_value(c["направление"].clone()).unwrap();
            let msg = c["сообщение"].as_str().unwrap();
            let reason = msg.split_once("отказ — ").unwrap().1.to_string();
            out.push((d, reason, c.clone()));
        }
    }
    out
}

#[tokio::test]
async fn every_recorded_reject_becomes_one_line() {
    let (s, _j, dir) = setup("rec").await;
    let files = SignalFiles::start(dir.clone(), s);
    let cs = cases();
    assert_eq!(cs.len(), 18, "в записи 18 отказов");
    for (d, reason, calc) in cs.clone() {
        let at = chrono::Utc::now();
        files.send(Box::new(move || {
            Some(signal_line::dir_line(Dir {
                at,
                src: "calc",
                net: Ok("bsc".into()),
                d: &d,
                kind: None,
                reason: Some(&reason),
                calc: Some(calc),
                sieve: None,
                start: None,
                audit: false,
            }))
        }));
    }
    let t = Instant::now();
    while files.status().written < 18 || files.queued() > 0 {
        assert!(t.elapsed() < Duration::from_secs(10), "запись не дошла");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut lines = vec![];
    for e in std::fs::read_dir(&dir).unwrap().flatten() {
        lines.extend(episode_files::read(&e.path(), 1000).unwrap().0);
    }
    assert_eq!(lines.len(), 18, "каждое решение — одна строка");
    for (d, reason, calc) in &cs {
        let want = reject_shape::shape(reason);
        let hit = lines
            .iter()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .find(|v| {
                v["reason"] == json!(reason)
                    && v["buy_on"] == json!(d.buy_on)
                    && v["sell_on"] == json!(d.sell_on)
            })
            .unwrap_or_else(|| panic!("нет строки: {reason}"));
        assert_eq!(hit["decision"], "reject");
        assert_eq!(hit["code"], json!(want));
        assert_eq!(hit["coin"], json!(d.asset));
        assert_eq!(hit["calc"]["profit_usd"], calc["profit_usd"]);
        assert_eq!(hit["calc"]["строки_затрат"], calc["строки_затрат"]);
        assert_eq!(hit["v"], json!(signal_line::VERSION));
    }
}

#[tokio::test]
async fn full_queue_loses_and_counts_without_waiting() {
    let (s, j, dir) = setup("full").await;
    let files = SignalFiles::start(dir, s.clone());
    let lost = Lost::default();
    let (started_tx, started_rx) = std::sync::mpsc::channel::<()>();
    let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
    // Задача, занимающая поток записи, пока тест не отпустит.
    assert!(signal_rec::offer(
        &files,
        2,
        &lost,
        &s,
        &j,
        Box::new(move || {
            let _ = started_tx.send(());
            let _ = release_rx.recv();
            None
        }),
    ));
    started_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    let t = Instant::now();
    for _ in 0..2 {
        assert!(signal_rec::offer(
            &files,
            2,
            &lost,
            &s,
            &j,
            Box::new(|| None)
        ));
    }
    assert!(!signal_rec::offer(
        &files,
        2,
        &lost,
        &s,
        &j,
        Box::new(|| None)
    ));
    assert!(!signal_rec::offer(
        &files,
        2,
        &lost,
        &s,
        &j,
        Box::new(|| None)
    ));
    assert!(t.elapsed() < Duration::from_secs(1), "постановка не ждёт");
    assert_eq!(lost.total(), 2);
    assert_eq!(files.queued(), 2);
    release_tx.send(()).unwrap();
}
