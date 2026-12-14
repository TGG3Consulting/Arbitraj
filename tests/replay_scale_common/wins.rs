//! Файл: tests/replay_scale_common/wins.rs
//! Что делает: строки окон для тестов масштаба cycle_replay (см. шапку mod.rs): «wa» — лёгкое, время кадров bingx в
//! файле убывает (старый путь feed_window.rs); «wh» — тяжёлое: кадры bingx по времени (стаканы CAKE/TWT, ответ
//! подписки, поток Snapshot — ошибка разбора, Trades — пропуск), кадры mexc (без запросов), строка не JSON, точки DEX
//! (каждая 10-я — со временем раньше соседних строк, каждая 13-я — сторона Buy); «w0» — только кадры; «wx» — файла нет.
//! Кто вызывает: tests/replay_scale_common/mod.rs.
//! От чего зависит: arb::core::window_info::WindowInfo.

use arb::core::types::{Asset, Direction};
use arb::core::window_info::WindowInfo;
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;

use super::{frame, msgs, point};

/// Что делает: окна: (id, строки файла — пусто: файла нет, точек). Принимает: t0 (нс), точек тяжёлого, цену DEX.
pub fn all(t0: i64, heavy: usize, price: Decimal) -> Vec<(String, Vec<String>, usize)> {
    let [cake, twt, ack] = msgs();
    let base = t0 + 2_000_000;
    let wa = vec![
        point(base + 5, "Sell", price),
        frame("bingx", "Book", base + 40, &cake),
        frame("bingx", "Book", base + 10, &twt),
        point(base + 45, "Sell", price),
        point(base + 15, "Buy", price),
    ];
    let mut wh = vec!["не JSON".to_string()];
    for j in 0..heavy as i64 {
        let msg = if j % 7 == 3 {
            &ack
        } else if j % 2 == 0 {
            &cake
        } else {
            &twt
        };
        wh.push(frame("bingx", "Book", base + j * 1000, msg));
        if j % 50 == 7 {
            wh.push(frame("bingx", "Snapshot", base + j * 1000 + 1, &cake));
        }
        if j % 5 == 0 {
            wh.push(frame("mexc", "Book", base + j * 1000 + 2, &cake));
            wh.push(frame("bingx", "Trades", base + j * 1000 + 3, "{}"));
        }
        let at = if j % 10 == 9 {
            base + (j - 25) * 1000 + 300
        } else {
            base + j * 1000 + 500
        };
        let side = if j % 13 == 0 { "Buy" } else { "Sell" };
        wh.push(point(at, side, price));
    }
    let w0 = vec![frame("bingx", "Book", base, &cake)];
    vec![
        ("wa".into(), wa, 3),
        ("wh".into(), wh, heavy),
        ("w0".into(), w0, 0),
        ("wx".into(), vec![], 3),
    ]
}

/// Что делает: сводка окна для базы. Принимает: id, монету, направление, начало, точек. Ошибок нет.
pub fn info(id: &str, asset: Asset, d: Direction, t0: DateTime<Utc>, pts: usize) -> WindowInfo {
    WindowInfo {
        id: id.into(),
        asset,
        dry: true,
        directions: vec![d],
        venues: vec![],
        started_at: t0,
        ended_at: None,
        max_profit: Default::default(),
        max_profit_unbounded: None,
        deals: vec![],
        outcome: None,
        frames: 0,
        lost: 0,
        bytes: 0,
        dex_points: pts as u64,
        maxwins: vec![],
        rejects: vec![],
        busy: vec![],
        queue_traces: vec![],
        stopped: None,
        close_reason: None,
    }
}
