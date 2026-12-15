//! Файл: tests/replay_win_ck.rs
//! Что проверяет: (1) контрольная точка ВНУТРИ окна (src/replay/win_ck.rs, walk_save.rs, book_shadow.rs): прогон окна
//! обрывается посреди (паника в приёмнике после M частей), снимок прохода есть и он не с начала (j > 0), --resume
//! досчитывает с этого места — части (обрыв + досчёт) байт в байт равны частям прогона без обрыва и моментам
//! feed_window.rs of_window. Обратный ход времени — tests/replay_win_unsorted.rs.
//! Кадры — поток изменений стакана (Diff) с версиями: изменения до полного (ждут), полный, устаревшие, разрыв версий
//! (стакан недостоверен, изменения ждут), снова полный; плюс снимки торгового потока (Book) и не-стакан (Other).
//! Разбор кадра в тесте — TapView из текста кадра (serde), чтобы задать любые версии (tests/win_ck_common).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::replay::{win_job, win_ck, ckpt, feed_window}, arb::core::window_at.

mod replay_scale_common;

use std::collections::BTreeMap;
use std::time::Duration;

use arb::replay::moments::Moment;
use arb::replay::{ckpt, feed_window, win_ck, win_job};
mod win_ck_common;

use replay_scale_common as c;
use win_ck_common::{decode, info, lines, put, text};

/// Части окна: прогон с приёмником, который пишет отметку части и падает после stop частей.
fn run(
    dir: &std::path::Path,
    ck: &std::path::Path,
    id: &str,
    stop: usize,
) -> BTreeMap<usize, Vec<String>> {
    let w = info(id, 0);
    let mut got = BTreeMap::new();
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let need = |p: usize| ckpt::check_part(&ckpt::part_path(ck, "s", p)).is_none();
        let mut total = |_: usize, _: usize| {};
        let mut emit = |p: usize, ms: Vec<Moment>| {
            let mut t: Vec<String> = ms.iter().map(text).collect();
            t.sort();
            got.insert(p, t);
            ckpt::write_part(&ckpt::part_path(ck, "s", p), vec![]).unwrap();
            if got.len() == stop {
                panic!("обрыв");
            }
        };
        let c = win_ck::Ck {
            dir: ck,
            name: "s",
            every: Duration::ZERO,
        };
        win_job::window_ck(dir, &w, &decode, 5, &need, &mut total, &mut emit, Some(&c)).unwrap();
    }));
    assert_eq!(r.is_err(), stop > 0);
    got
}

#[test]
fn resume_mid_window_equals_clean() {
    let p = c::tmp("winck");
    let dir = p.join("windows");
    let l = lines(1_792_770_724_000_000_000, 1500, false);
    put(&dir, "wd", &l);
    let ck1 = p.join("ck1");
    let ck2 = p.join("ck2");
    std::fs::create_dir_all(&ck1).unwrap();
    std::fs::create_dir_all(&ck2).unwrap();
    let clean = run(&dir, &ck1, "wd", 0);
    assert!(clean.len() > 50, "частей {}", clean.len());
    let mut all: Vec<String> = clean.values().flatten().cloned().collect();
    all.sort();
    let mut want: Vec<String> = feed_window::of_window(&dir, &info("wd", 0), &decode)
        .iter()
        .map(text)
        .collect();
    want.sort();
    assert_eq!(all, want, "потоковый путь = of_window");
    let mut got = run(&dir, &ck2, "wd", 30);
    let snap: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(ck2.join("s.walk.json")).unwrap()).unwrap();
    let j = snap["j"].as_u64().unwrap();
    assert!(j > 0, "снимок не с начала");
    let more = run(&dir, &ck2, "wd", 0);
    for (k, v) in &more {
        assert!(
            got.insert(*k, v.clone()).is_none(),
            "часть {k} посчитана дважды"
        );
    }
    assert_eq!(
        got, clean,
        "обрыв + resume = без обрыва (снимок на точке {j})"
    );
}
