//! Файл: tests/lowload_583_parallel.rs
//! Что делает: решение 583 (часть H) — check.probe_parallel: пачка проб одним join (check/probe_parallel.rs) на числах
//! первого прохода бота Ethereum 8792 19.12.2026 (живой журнал: 544 монеты, 12:16 → 14:38:44 = 8 524 с, ≈ 15 669 мс
//! на монету; tax.max_age_s = 7200, tax.recheck_interval_s = 3600). Время — часы tokio на паузе (start_paused): проба
//! монеты — ожидание её времени, проход — пачками ширины P, как check/tax_pass.rs. Проверки:
//! - P = 1 (не задана) — проход 8 524 с: дольше tax.max_age_s (то, что было вживую);
//! - P = 3 — 2 851 с: меньше tax.recheck_interval_s, каждая монета перемеряется до срока; итоги — в порядке выдачи;
//! - М10: пробы разной длительности — пачка по самой долгой; ошибка одной монеты не трогает остальных;
//! - М13: время пачки, где часть монет взята с диска, — пробованным только их доля;
//! - ширина из настройки площадки: не задана — 1.
//!
//! Узла и проб нет (время пробы — из журнала), проверяется очередь пачек и её итог.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common (окружение), arb::venues::bsc_dex::check::probe_parallel.

mod route_common;

use std::time::Duration;

use serde_json::json;

use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::probe_parallel;
use arb::venues::bsc_dex::check::tax_progress::Progress;

/// Монет и время пробы одной монеты (журнал 8792).
const COINS: usize = 544;
const STEP_MS: u64 = 15_669;

/// Проход пачками ширины `p`: секунды на часах tokio и порядок итогов. Ошибок нет.
async fn pass(p: usize) -> (u64, Vec<usize>) {
    let start = tokio::time::Instant::now();
    let mut out = Vec::new();
    let coins: Vec<usize> = (0..COINS).collect();
    for chunk in coins.chunks(p) {
        let probes = chunk.iter().map(|&i| async move {
            tokio::time::sleep(Duration::from_millis(STEP_MS)).await;
            i
        });
        out.extend(probe_parallel::run(probes.collect()).await);
    }
    (start.elapsed().as_secs(), out)
}

#[tokio::test(start_paused = true)]
async fn parallel_pass_fits_recheck_interval() {
    let (one, order1) = pass(1).await;
    assert_eq!(one, 8_523, "по одной — как вживую ≈ 8 524 с");
    assert!(one > 7200, "дольше tax.max_age_s");
    let (three, order3) = pass(3).await;
    assert!(three < 3600, "P = 3: {three} с — меньше tax.recheck_interval_s");
    assert_eq!(order1, order3, "итоги в порядке выдачи");
}

#[tokio::test(start_paused = true)]
async fn slowest_probe_holds_batch_and_error_stays_alone() {
    // М10: пробы пачки разной длительности — пачка занимает самую долгую, а не сумму и не среднее (поэтому P = 3 не втрое
    // быстрее); проба с ошибкой, кончившаяся первой, не обрывает остальных, итоги — в порядке выдачи.
    let start = tokio::time::Instant::now();
    let probes = [(STEP_MS, true), (STEP_MS / 3, false), (STEP_MS * 13 / 10, true)].map(|(ms, good)| async move {
        tokio::time::sleep(Duration::from_millis(ms)).await;
        if good { Ok(ms) } else { Err("узел не ответил") }
    });
    let got = probe_parallel::run(Vec::from(probes)).await;
    assert_eq!(got, vec![Ok(STEP_MS), Err("узел не ответил"), Ok(STEP_MS * 13 / 10)]);
    let took = start.elapsed().as_millis() as u64;
    assert!((STEP_MS * 13 / 10..STEP_MS * 13 / 10 + 5).contains(&took), "пачка — по самой долгой пробе: {took} мс");
}

#[tokio::test]
async fn width_from_venue_setting() {
    let p = route_common::parts().await;
    assert_eq!(probe_parallel::width(&p.ctx), 1, "не задана — по одной");
    let v = Scope::Venue("bsc_dex".into());
    p.ctx.settings.set(probe_parallel::NAME, v, Some(json!(3)), "тест").await.unwrap();
    assert_eq!(probe_parallel::width(&p.ctx), 3);
}

#[test]
fn batch_time_is_shared_with_disk_coins() {
    // М13: в пачке из трёх пробована одна (две — с диска): ей — треть времени пачки, как если бы пробовались все три.
    let p = Progress::default();
    p.batch(3 * STEP_MS, 0, 3);
    assert_eq!(p.avg_ms(), None, "все с диска — не пишется");
    p.batch(3 * STEP_MS, 1, 3);
    assert_eq!(p.avg_ms(), Some(STEP_MS));
    p.batch(3 * STEP_MS, 3, 3);
    assert_eq!(p.avg_ms(), Some(STEP_MS), "пачка целиком — та же средняя");
    p.batch(900, 0, 3);
    assert_eq!(p.avg_ms(), Some(STEP_MS), "среднее прежнее, а не ноль");
}
