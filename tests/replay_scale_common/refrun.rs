//! Файл: tests/replay_scale_common/refrun.rs
//! Что делает: прогоны для тестов масштаба: эталон — прежний последовательный алгоритм cycle_replay (эпизод
//! moments.rs, окно feed_window.rs of_window целиком в памяти, линейный поиск расчёта calcs::Index::linear = прежний
//! nearest, один SettingsAt, row::text); новый — run::run_to в файл; счёт категорий строк (без сумм).
//! Кто вызывает: tests/replay_scale.rs, tests/replay_scale_resume.rs.
//! От чего зависит: arb::replay.

use std::path::Path;

use arb::replay::{calcs, eval, feed_window, moments, row, run, settings_at};

/// Эталон: прежний последовательный прогон.
pub async fn reference(p: &Path) -> String {
    let a = arb::replay::db::open_ro(&p.join("arb.sqlite"), "episodes").unwrap();
    let led = arb::replay::db::open_ro(&p.join("ledger.sqlite"), "core_state").unwrap();
    let data = arb::replay::db::load(&a, &led).unwrap();
    let mut sa = settings_at::SettingsAt::new(
        data.settings.clone(),
        data.history.clone(),
        p.with_extension("ref"),
    )
    .unwrap();
    let idx = calcs::Index::linear(&data.calcs);
    let mut ms = vec![];
    for e in &data.episodes {
        ms.extend(moments::of_episode(&p.join("episodes"), e));
    }
    for w in &data.windows {
        ms.extend(feed_window::of_window(
            &p.join("windows"),
            w,
            &super::decode,
        ));
    }
    let mut rows = vec![];
    for m in &ms {
        rows.push(eval::one(m, &idx, &mut sa).await);
    }
    sa.close();
    row::text(rows)
}

/// Новый прогон в файл. Возвращает (текст, ожиданий ресурсов).
pub async fn fresh(
    p: &Path,
    tag: &str,
    f: impl Fn(&mut run::Opts),
) -> Result<(String, u64), String> {
    let mut o = run::Opts::new(p.to_path_buf(), p.with_extension(format!("t_{tag}")));
    f(&mut o);
    let out = p.with_extension(format!("o_{tag}.jsonl"));
    let d = run::run_to(&o, &super::decode, &out).await?;
    let t = std::fs::read_to_string(&out).unwrap();
    let _ = std::fs::remove_file(&out);
    Ok((t, d.waits))
}

pub fn count(t: &str) -> String {
    let rows = row::parse(t).unwrap();
    let n = |k: &str| rows.iter().filter(|r| r.category == k).count();
    format!(
        "строк {}, точно {}, приблизительно {}, нет входа {}",
        rows.len(),
        n(row::EXACT),
        n(row::APPROX),
        n(row::NO_INPUT)
    )
}
