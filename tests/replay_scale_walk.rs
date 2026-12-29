//! Файл: tests/replay_scale_walk.rs
//! Что проверяет: потоковый стакан окна (src/replay/win_walk.rs) и моменты окна частями (src/replay/win_job.rs) дают
//! РОВНО то же, что core/window_at.rs books_before на каждую точку и feed_window.rs of_window (Debug-текст стакана или
//! причины байт в байт), на окне со структурой бота из записанных кадров BingX (tests/replay_scale_common/wins.rs:
//! кадры не запрашиваемой биржи, Snapshot — ошибка разбора, Trades, строка не JSON, точки не по порядку времени).
//! Окно, где время кадров запрашиваемой биржи убывает, win_scan.rs помечает (тогда идёт старый путь).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::replay::{win_scan, win_walk, win_job, feed_window, moments}, arb::core::window_at.

mod replay_scale_common;

use std::collections::BTreeMap;

use arb::core::types::{Asset, VenueId};
use arb::core::window_at::books_before;
use arb::replay::moments::{Feed, Moment};
use arb::replay::{feed_window, win_job, win_scan, win_walk};
use replay_scale_common as c;
use rust_decimal::Decimal;

fn cake() -> Asset {
    Asset {
        chain: None,
        ticker: "CAKE".into(),
        contract: Some(
            "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82"
                .parse()
                .unwrap(),
        ),
    }
}

/// Окна (id → строки) записаны в папку; возвращает папку.
fn write(name: &str) -> (std::path::PathBuf, BTreeMap<String, Vec<String>>) {
    let p = c::tmp(name).join("windows");
    let mut m = BTreeMap::new();
    for (id, lines, _) in c::wins::all(1_792_770_724_000_000_000, 300, Decimal::ONE) {
        if !lines.is_empty() {
            let body = lines.join("\n") + "\n";
            std::fs::write(
                p.join(format!("{id}.jsonl.zst")),
                zstd::encode_all(body.as_bytes(), 3).unwrap(),
            )
            .unwrap();
        }
        m.insert(id, lines);
    }
    (p, m)
}

/// Debug-текст стакана точки момента.
fn feed_text(m: &Moment) -> String {
    match &m.feed {
        Feed::Point { books, price, dex } => format!("{price} {dex} {books:?}"),
        Feed::Missing(w) => format!("нет: {w}"),
        Feed::Ep { .. } => "эпизод".into(),
    }
}

#[test]
fn stream_equals_books_before() {
    let (dir, wins) = write("walk");
    let rows = &wins["wh"];
    let path = dir.join("wh.jsonl.zst");
    let scan = win_scan::scan(&path).unwrap();
    assert!(scan.unsorted.is_empty(), "кадры bingx по времени");
    assert_eq!(scan.pts.len(), 300);
    let mut order: Vec<usize> = (0..scan.pts.len()).collect();
    order.sort_by_key(|&i| scan.pts[i].at.timestamp_nanos_opt());
    let q: Vec<(VenueId, i64)> = order
        .iter()
        .map(|&i| {
            (
                scan.pts[i].cex().clone(),
                scan.pts[i].at.timestamp_nanos_opt().unwrap(),
            )
        })
        .collect();
    let mut s = win_walk::Stream::open(&path, &cake(), &c::decode, &q).unwrap();
    for (v, ns) in &q {
        let got = format!("{:?}", s.at(v, *ns));
        let mut b = books_before(rows, std::slice::from_ref(v), &cake(), *ns, &c::decode);
        assert_eq!(
            got,
            format!("{:?}", b.remove(v).unwrap()),
            "{} на {ns}",
            v.0
        );
    }
    let wa = win_scan::scan(&dir.join("wa.jsonl.zst")).unwrap();
    assert!(
        wa.unsorted.contains(&VenueId("bingx".into())),
        "убывание времени замечено"
    );
}

#[test]
fn parts_equal_of_window() {
    let (dir, _) = write("parts");
    let t0 = chrono::DateTime::<chrono::Utc>::from_timestamp_nanos(1_792_770_724_000_000_000);
    for (id, pts) in [("wh", 300), ("wa", 3), ("w0", 0), ("wx", 3)] {
        let d = arb::core::types::Direction {
            asset: cake(),
            buy_on: VenueId("bingx".into()),
            sell_on: VenueId("bsc_dex".into()),
            buy_cash: arb::core::types::Cash::Base,
            sell_cash: arb::core::types::Cash::Base,
        };
        let w = c::wins::info(id, cake(), d, t0, pts);
        let want: Vec<String> = feed_window::of_window(&dir, &w, &c::decode)
            .iter()
            .map(|m| format!("{} {} {}", m.id, m.t, feed_text(m)))
            .collect();
        let mut got: Vec<(usize, String)> = vec![];
        let mut np = 0;
        let mut total = |_: usize, parts: usize| np = parts;
        let mut emit = |p: usize, ms: Vec<Moment>| {
            got.extend(
                ms.iter()
                    .map(|m| (p, format!("{} {} {}", m.id, m.t, feed_text(m)))),
            );
        };
        win_job::window(&dir, &w, &c::decode, 7, &|_| true, &mut total, &mut emit).unwrap();
        for (p, _) in &got {
            assert!(*p < np.max(1), "{id}: номер части");
        }
        let mut got: Vec<String> = got.into_iter().map(|(_, t)| t).collect();
        got.sort();
        let mut want = want;
        want.sort();
        assert_eq!(got, want, "{id}: моменты те же");
    }
}
