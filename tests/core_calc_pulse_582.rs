//! Файл: tests/core_calc_pulse_582.rs
//! Что делает: решение 582, часть E — тест T7 правил сторожа «расчёты встали» (core/calc_pulse.rs judge).
//! Ряды счётчиков — синтетика по фактам 8792 19.12 (calcstop/facts.md: тики идут, 11:37:22–12:02:29 ни одного
//! законченного расчёта → R1 и R2); тихий рынок (тики идут, пересчёты кончаются, расчётов нет) — тревоги нет; экземпляр
//! без бирж (тиков нет, поиск циклов DEX ↔ DEX идёт дольше окна) — R3; все пересчёты площадки окна отложены — R4;
//! отвязанная котировка старше окна — R6. Н3 критики реализации: R4 срабатывает от двух монет или двух окон подряд, R5 —
//! от двух окон подряд (fire).
//! R5 — на снимке НАСТОЯЩЕЙ очереди узла (node/queue.rs Pace): ждущий Quote стоит дольше T. Вывод по записи
//! node.queue_load 8792 (tests/data/calcstop_582/queue_load_8792_1219.txt, 12:44:03): Quote выдан после 109 402 мс —
//! значит, в ту минуту старейший ждал дольше T = 15 000 мс (profit.calc_timeout_ms бота 8792) и R5 сработал бы
//! (запись даёт макс. ожидание ВЫДАННЫХ, снимок — текущего старейшего: это вывод, не равенство). Тест ставит ждущего
//! на столько же за занятым местом очереди и проверяет снимок и правило. Вторая запись 8792 (eth_bot_queue_report_1219.txt,
//! 12:22–13:50): среднее ожидание Check за минуту до 192 402 мс — тот же вывод для Check.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core::{calc_pulse, calc_pulse_text, cycle_pulse}, arb::venues::bsc_dex::node::queue,
//! arb::gateway::{urgency, wait_board}, tests/data/calcstop_582 (обе записи).

use std::time::Duration;

use arb::core::calc_pulse::{Hit, Pulse, fire, judge};
use arb::core::calc_pulse_text::rule_text;
use arb::core::cycle_pulse::CycleSnap;
use arb::gateway::urgency::Urgency as C;
use arb::venues::bsc_dex::node::queue::Pace;

/// Окно и срок бота 8792 (calcstop/facts.md: profit.calc_timeout_ms 15000; окно — правило max(60, 4·T)).
const T: Duration = Duration::from_millis(15_000);
const N: Duration = Duration::from_secs(60);

/// Снимок со счётчиками: (тики, пересчётов начато/кончено, расчётов начато/кончено).
fn at(ticks: u64, passes: (u64, u64), calcs: (u64, u64)) -> Pulse {
    Pulse { ticks, passes, calcs, ..Default::default() }
}

/// Факты 8792: тики идут, пересчёты и расчёты не кончаются — R1 и R2.
#[test]
fn stall_8792_fires_r1_r2() {
    let prev = at(10_000, (5_000, 4_990), (300, 290));
    let cur = at(14_000, (5_010, 4_990), (305, 290));
    let hits = judge(&prev, &cur, N, T);
    assert!(hits.contains(&Hit::NoPasses { ticks: 4_000, inflight: 20 }), "{hits:?}");
    assert!(hits.contains(&Hit::NoCalcs { inflight: 15 }), "{hits:?}");
    for h in &hits {
        assert!(!rule_text(h).is_empty());
    }
}

/// Тихий рынок: тики идут, пересчёты кончаются (NoPrice / Below), расчётов нет — тревоги нет.
#[test]
fn quiet_market_is_ok() {
    let prev = at(10_000, (5_000, 5_000), (300, 300));
    let cur = at(12_000, (6_000, 5_999), (300, 300));
    assert!(judge(&prev, &cur, N, T).is_empty());
    // Совсем пустой рынок — тиков нет, ничего не идёт.
    assert!(judge(&cur, &cur, N, T).is_empty());
}

/// Экземпляр без бирж (579): тиков нет, поиск циклов DEX ↔ DEX идёт дольше окна — R3.
#[test]
fn dex_only_cycle_scan_fires_r3() {
    let prev = Pulse::default();
    let snap = CycleSnap { pushed: 40, begun: 12, done: 11, running_ms: Some(N.as_millis() as u64 + 1) };
    let cur = Pulse { cycles: vec![("eth_dex".into(), snap)], ..Default::default() };
    let hits = judge(&prev, &cur, N, T);
    assert_eq!(hits, vec![Hit::CycleLong { venue: "eth_dex".into(), ms: N.as_millis() as u64 + 1 }]);
}

/// R4: все пересчёты площадки окна отложены по сроку; R6: отвязанная котировка старше окна.
#[test]
fn all_late_and_old_detached() {
    let mut prev = Pulse::default();
    prev.dirs.insert("eth_dex".into(), [100, 5]);
    let mut cur = prev.clone();
    cur.dirs.insert("eth_dex".into(), [100, 42]);
    cur.detached = (3, Some(N + Duration::from_secs(1)));
    let hits = judge(&prev, &cur, N, T);
    assert!(hits.contains(&Hit::AllLate { venue: "eth_dex".into(), late: 37 }), "{hits:?}");
    assert!(hits.contains(&Hit::Detached { alive: 3, ms: 61_000 }), "{hits:?}");
    // Посчитано хоть одно — R4 нет.
    cur.dirs.insert("eth_dex".into(), [101, 42]);
    assert!(!judge(&prev, &cur, N, T).iter().any(|h| matches!(h, Hit::AllLate { .. })));
}

/// R5 на снимке настоящей очереди узла: ждущий Quote стоит столько же, сколько Quote ждал в записи 12:44:03.
#[tokio::test(start_paused = true)]
async fn queue_snapshot_fires_r5() {
    let p = format!("{}/tests/data/calcstop_582/queue_load_8792_1219.txt", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let line = text.lines().find(|l| l.starts_with("12:44:03")).expect("строка 12:44:03");
    let toks: Vec<&str> = line.split_whitespace().collect();
    let qu = toks[toks.iter().position(|t| *t == "Qu").expect("Qu") + 1];
    let max_ms: f64 = qu.split('/').nth(3).and_then(|v| v.parse().ok()).expect("макс. ожидание Quote");
    let waited = Duration::from_millis(max_ms as u64);
    assert!(waited > T, "в записи Quote ждал {waited:?} — больше T");
    let pace = Pace::default();
    // Место узла занято на 2× ожидание записи — ждущий Quote стоит за ним.
    pace.take(C::Background, waited * 2, 0.0).await;
    let p2 = pace.clone();
    let q = tokio::spawn(async move { p2.take(C::Quote, Duration::from_millis(1), 0.0).await });
    tokio::time::sleep(waited).await;
    let snap = pace.snapshot();
    assert_eq!(snap.waiting[2], 1, "ждёт один Quote");
    assert!(snap.oldest_ms[2] >= waited.as_millis() as u64, "старейший Quote {} мс", snap.oldest_ms[2]);
    let cur = Pulse { queues: vec![("eth_dex".into(), snap)], ..Default::default() };
    let hits = judge(&Pulse::default(), &cur, N, T);
    assert!(matches!(hits.as_slice(), [Hit::QueueOld { class: 2, .. }]), "{hits:?}");
    q.abort();
}

/// R5 по второй записи 8792 (eth_bot_queue_report_1219.txt, 12:22–13:50): наибольшее СРЕДНЕЕ ожидание Check за минуту
/// (13:16:03, 192 402 мс) больше T — значит, старейший ждал ещё дольше и R5 сработал бы в каждой такой минуте; снимок
/// настоящей очереди с ждущим Check столько же — правило срабатывает.
#[tokio::test(start_paused = true)]
async fn queue_snapshot_fires_r5_on_second_record() {
    let p = format!("{}/tests/data/calcstop_582/eth_bot_queue_report_1219.txt", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let worst = text
        .lines()
        .filter(|l| l.contains("| Check "))
        .filter_map(|l| l.split("| Check ").nth(1)?.split_whitespace().next()?.parse::<u64>().ok())
        .max()
        .expect("строки node.queue_load");
    let minutes_over_t = text
        .lines()
        .filter_map(|l| l.split("| Check ").nth(1)?.split_whitespace().next()?.parse::<u64>().ok())
        .filter(|ms| *ms > T.as_millis() as u64)
        .count();
    assert!(minutes_over_t > 0, "минут со средним ожиданием Check > T нет");
    let waited = Duration::from_millis(worst);
    let pace = Pace::default();
    pace.take(C::Background, waited * 2, 0.0).await;
    let p2 = pace.clone();
    let q = tokio::spawn(async move { p2.take(C::Check, Duration::from_millis(1), 0.0).await });
    tokio::time::sleep(waited).await;
    let snap = pace.snapshot();
    let cur = Pulse { queues: vec![("eth_dex".into(), snap)], ..Default::default() };
    let hits = judge(&Pulse::default(), &cur, N, T);
    assert!(matches!(hits.as_slice(), [Hit::QueueOld { class: 1, .. }]), "{hits:?}");
    q.abort();
}

/// Н3: одна медленная монета за окно в тихом рынке — R4 не срабатывает; две монеты или два окна подряд — срабатывает;
/// R5 — только два окна подряд.
#[test]
fn r4_r5_need_confirmation() {
    let r4 = Hit::AllLate { venue: "eth_dex".into(), late: 2 };
    let r5 = Hit::QueueOld { venue: "eth_dex".into(), class: 1, ms: 20_000 };
    let one = Pulse { late_coins: [("eth_dex".to_string(), 1)].into(), ..Default::default() };
    let two = Pulse { late_coins: [("eth_dex".to_string(), 2)].into(), ..Default::default() };
    let raw = vec![r4.clone(), r5.clone()];
    assert!(fire(&raw, &[], &one).is_empty(), "одна монета, первое окно");
    assert_eq!(fire(&raw, &[], &two), vec![r4.clone()], "две монеты — R4");
    assert_eq!(fire(&raw, &raw, &one), raw, "второе окно подряд — R4 и R5");
    let other = Hit::QueueOld { venue: "bsc_dex".into(), class: 1, ms: 20_000 };
    assert!(fire(std::slice::from_ref(&r5), &[other], &one).is_empty(), "R5 другой площадки не подтверждает");
}
