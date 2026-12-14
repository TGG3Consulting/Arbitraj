//! Файл: tests/replay_scale_resume.rs
//! Что проверяет: контрольные точки прогона cycle_replay (src/replay/ckpt.rs, run.rs): без --resume непустая папка —
//! отказ; другие параметры (K) при --resume — отказ; «обрыв» (удалены отметки «готов» и части 0 и 3 всех
//! источников, часть 5 битая) — --resume пересчитывает только недостающее (целые части не переписаны: время
//! изменения то же) и даёт тот же файл, что эталон прежней версии.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::replay, tests/replay_scale_common.

mod replay_scale_common;

use std::path::{Path, PathBuf};

use arb::replay::run;
use replay_scale_common as c;
use replay_scale_common::refrun::{fresh, reference};

/// Файлы частей и время изменения.
fn parts(ck: &Path) -> Vec<(PathBuf, std::time::SystemTime)> {
    let mut v: Vec<_> = std::fs::read_dir(ck)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.to_string_lossy().ends_with(".jsonl"))
        .map(|p| {
            let m = std::fs::metadata(&p).unwrap().modified().unwrap();
            (p, m)
        })
        .collect();
    v.sort();
    v
}

#[tokio::test]
async fn resume_counts_only_missing() {
    let p = c::tmp("res");
    c::build(&p, 5, 300).await;
    let want = reference(&p).await;
    let ck = p.with_extension("ck");
    let _ = std::fs::remove_dir_all(&ck);
    let set = |resume: bool, k: usize| {
        let ck = ck.clone();
        move |o: &mut run::Opts| {
            o.threads = 4;
            o.part_points = k;
            o.ckpt = Some(ck.clone());
            o.resume = resume;
        }
    };
    let (a, _) = fresh(&p, "r1", set(false, 9)).await.unwrap();
    assert!(a == want, "первый прогон");
    assert!(
        fresh(&p, "r2", set(false, 9)).await.is_err(),
        "непустая папка без --resume"
    );
    assert!(
        fresh(&p, "r3", set(true, 8)).await.is_err(),
        "другие параметры"
    );
    // «Обрыв»: у тяжёлого окна нет отметки, части 0 и 3 удалены, часть 5 битая; у эпизода нет отметки.
    let before = parts(&ck);
    let mut gone = vec![];
    for (path, _) in &before {
        let n = path.file_name().unwrap().to_string_lossy().to_string();
        if n.ends_with(".p000000.jsonl") || n.ends_with(".p000003.jsonl") {
            std::fs::remove_file(path).unwrap();
            gone.push(path.clone());
        }
        if n.ends_with(".p000005.jsonl") {
            std::fs::write(path, "{\"id\":\"обрыв\"").unwrap();
            gone.push(path.clone());
        }
    }
    for e in std::fs::read_dir(&ck).unwrap() {
        let e = e.unwrap().path();
        if e.extension().is_some_and(|x| x == "done") {
            std::fs::remove_file(e).unwrap();
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(1100));
    let (b, _) = fresh(&p, "r4", set(true, 9)).await.unwrap();
    assert!(b == want, "--resume: тот же файл");
    for (path, m) in &before {
        let now = std::fs::metadata(path).unwrap().modified().unwrap();
        if gone.contains(path) {
            assert!(now > *m, "{}: пересчитана", path.display());
        } else {
            assert_eq!(now, *m, "{}: целая часть не переписана", path.display());
        }
    }
}
