//! Файл: tests/replay_win_unsorted.rs
//! Что проверяет: биржа с обратным временем кадров в файле окна (book_unsorted.rs, запасной путь win_src.rs — файл
//! читается потоком, строки не держатся) — стакан каждой точки байт в байт равен core/window_at.rs books_before;
//! пересборки с нуля были (счётчик progress.rs REBUILDS). Кадры — tests/win_ck_common (изменения с версиями и т.д.).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::replay::{win_job, progress}, arb::core::window_at.

mod replay_scale_common;
mod win_ck_common;

use arb::core::types::VenueId;
use arb::core::window_at::books_before;
use arb::replay::moments::{Feed, Moment};
use arb::replay::win_job;
use replay_scale_common as c;
use win_ck_common::{decode, info, lines, put};

#[test]
fn unsorted_equals_books_before() {
    let p = c::tmp("winun");
    let dir = p.join("windows");
    let l = lines(1_792_770_724_000_000_000, 900, true);
    put(&dir, "wu", &l);
    let before = arb::replay::progress::REBUILDS.load(std::sync::atomic::Ordering::Relaxed);
    let mut n = 0;
    let mut total = |_: usize, _: usize| {};
    let v = VenueId("bingx".into());
    let mut emit = |_: usize, ms: Vec<Moment>| {
        for m in ms {
            let Feed::Point { books, .. } = &m.feed else {
                panic!("нет точки")
            };
            let ns = m.t.timestamp_nanos_opt().unwrap();
            let mut b = books_before(&l, std::slice::from_ref(&v), &c::cake(), ns, &decode);
            let want = format!("{:?}", b.remove(&v).unwrap().map(|x| x.book));
            assert_eq!(format!("{:?}", books["bingx"]), want, "{}", m.id);
            n += 1;
        }
    };
    win_job::window(
        &dir,
        &info("wu", 0),
        &decode,
        4,
        &|_| true,
        &mut total,
        &mut emit,
    )
    .unwrap();
    assert_eq!(n, 300);
    let after = arb::replay::progress::REBUILDS.load(std::sync::atomic::Ordering::Relaxed);
    assert!(after > before, "пересборки с нуля были");
}

/// Замер (вручную, CI replay-hot-bench): окно с обратным временем кадров — новый путь (book_unsorted.rs) против
/// старого алгоритма (books_before на каждую точку, как book_walk.rs до 15.12.2026); стаканы равны. Строка «ЗАМЕР».
#[test]
#[ignore = "вручную: замер времени (replay-hot-bench.yml), не проверка"]
fn bench_unsorted_vs_old() {
    let n: usize = std::env::var("BENCH_FRAMES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(30000);
    let p = c::tmp("winbench");
    let dir = p.join("windows");
    let l = lines(1_792_770_724_000_000_000, n, true);
    put(&dir, "wb", &l);
    let v = VenueId("bingx".into());
    let mut got = vec![];
    let t = std::time::Instant::now();
    let mut total = |_: usize, _: usize| {};
    let mut emit = |_: usize, ms: Vec<Moment>| {
        for m in ms {
            if let Feed::Point { books, .. } = &m.feed {
                got.push((
                    m.t.timestamp_nanos_opt().unwrap(),
                    format!("{:?}", books["bingx"]),
                ));
            }
        }
    };
    win_job::window(
        &dir,
        &info("wb", 0),
        &decode,
        64,
        &|_| true,
        &mut total,
        &mut emit,
    )
    .unwrap();
    let new = t.elapsed();
    let t = std::time::Instant::now();
    let mut same = 0;
    for (ns, g) in &got {
        let mut b = books_before(&l, std::slice::from_ref(&v), &c::cake(), *ns, &decode);
        if format!("{:?}", b.remove(&v).unwrap().map(|x| x.book)) == *g {
            same += 1;
        }
    }
    let old = t.elapsed();
    eprintln!(
        "ЗАМЕР обратное время: кадров {n}, точек {}, новый {:.2} с, старый (books_before на точку) {:.2} с, \
         ускорение ×{:.0}, равных стаканов {same}/{}",
        got.len(),
        new.as_secs_f64(),
        old.as_secs_f64(),
        old.as_secs_f64() / new.as_secs_f64().max(1e-9),
        got.len()
    );
    assert_eq!(same, got.len());
}
