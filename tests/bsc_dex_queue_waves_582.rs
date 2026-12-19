//! Файл: tests/bsc_dex_queue_waves_582.rs
//! Что делает: решение 582, часть A — тест T2 (продолжение tests/bsc_dex_queue_live_582.rs) на второй живой записи бота
//! Ethereum 8792 (tests/data/calcstop_582/eth_bot_queue_report_1219.txt, node.queue_load 12:22–13:50 поминутно, сервер
//! 19.12): выдача шла волнами — Check то 150–300 вызовов/с, то 10–30 при спросе ≈ выдаче (отчёт сервера), ожидание до
//! 192 с, Trade 2–15 мс. Строка 12:53:03 (темп 3000 фикс., Check 300/с, Trade 90/с, всего 486/с — наибольшая выдача Check
//! при темпе 3000). Поток приходов — по выдаче строки (спрос ≈ выдаче — гипотеза по отчёту сервера; остаток Σ − Check −
//! Trade — классом Background: класс остатка в записи не назван, гипотеза); хвост Check — по Литтлу: ожидание ср. ×
//! выдача / вес (гипотеза); grace 200 и окно 2000 — настройки 8792 (judge.md 12:21), доля фона 25 (calcstop/facts.md).
//! Проверки: хвост выбран за ≤ N·w / (R − λ) + 50 мс; после хвоста при ПОСТОЯННОМ спросе выдача Check по секундам — в
//! пределах ±50 % спроса (очередь 582 волн сама не делает) и ожидание Check ≤ grace + 50 мс; пробуждений ≤ 3 на выдачу.
//! Причину волн на живом боте этот тест не доказывает (спрос по секундам в записи нет). Проверено только тестами.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::node::queue, arb::gateway::urgency, tests/data/calcstop_582.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use arb::gateway::urgency::Urgency as C;
use arb::venues::bsc_dex::node::queue::{Dynamic, Pace, Shares};
use tokio::time::Instant;

/// Вес места, вызовов (как в bsc_dex_queue_live_582.rs: время места w / R = 1 мс — разрешение таймера tokio).
const W: usize = 3;
/// Доля фона бота 8792 (calcstop/facts.md).
const BG_SHARE: f64 = 25.0;
/// grace и окно спроса 8792 (bsc.node_starve_guard_ms 200, bsc.node_demand_window_ms 2000 — judge.md 12:21).
const GRACE: Duration = Duration::from_millis(200);
const WINDOW: Duration = Duration::from_millis(2_000);
/// Сколько секунд смотреть выдачу после хвоста.
const STEADY_S: usize = 10;

/// Строка записи: (темп, Σ выдано/с, Check ожидание ср. мс, Check выдано/с, Trade выдано/с).
fn row(time: &str) -> (f64, f64, f64, f64, f64) {
    let p = format!("{}/tests/data/calcstop_582/eth_bot_queue_report_1219.txt", env!("CARGO_MANIFEST_DIR"));
    let text = std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{p}: {e}"));
    let line = text.lines().find(|l| l.starts_with(time)).unwrap_or_else(|| panic!("нет строки {time}"));
    let nums: Vec<f64> = line[time.len()..]
        .split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .map(|s| s.parse().expect("число"))
        .collect();
    // rps, Σ, Check ср., Check выдано, Quote ср., Trade ср., Trade выдано.
    assert_eq!(nums.len(), 7, "{time}: разбор строки {nums:?}");
    (nums[0], nums[1], nums[2], nums[3], nums[6])
}

/// Запись запросов: (класс, приход, ожидание).
type Log = Arc<Mutex<Vec<(C, Instant, Duration)>>>;

/// Один запрос: приход, место, запись в журнал теста.
fn request(p: &Pace, class: C, sh: Shares, dy: Dynamic, log: &Log) {
    let (p, log) = (p.clone(), log.clone());
    tokio::spawn(async move {
        let at = Instant::now();
        p.take_calls(class, W, sh, dy).await;
        log.lock().unwrap().push((class, at, at.elapsed()));
    });
}

/// T2 на строке 12:53:03 второй записи: хвост, затем постоянный поток без волн.
#[tokio::test(start_paused = true)]
async fn steady_demand_gives_steady_check_1253() {
    let (rate, total, check_wait_ms, check, trade) = row("12:53:03");
    let rest = (total - check - trade).max(0.0);
    let sh = Shares { background: BG_SHARE, verify: 0.0, grace: Some(GRACE) };
    let dy = Dynamic { base_rps: rate, adapt: None, window: Some(WINDOW) };
    let pace = Pace::default();
    let log: Log = Arc::default();
    let t0 = Instant::now();
    // Хвост Check по Литтлу: ожидание ср. × выдача / вес.
    let tail = (check_wait_ms / 1000.0 * check / W as f64).round() as usize;
    assert!(tail > 0, "хвост пуст");
    for _ in 0..tail {
        request(&pace, C::Check, sh, dy, &log);
    }
    let mut gens = vec![];
    for (class, cps) in [(C::Trade, trade), (C::Check, check), (C::Background, rest)] {
        if cps <= 0.0 {
            continue;
        }
        let (p, log) = (pace.clone(), log.clone());
        let every = Duration::from_secs_f64(W as f64 / cps);
        gens.push(tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            loop {
                tick.tick().await;
                request(&p, class, sh, dy, &log);
            }
        }));
    }
    let bound = Duration::from_secs_f64(tail as f64 * W as f64 / (rate - total)) + Duration::from_millis(50);
    tokio::time::sleep(bound + Duration::from_secs(STEADY_S as u64 + 1)).await;
    for g in gens {
        g.abort();
    }
    let log = log.lock().unwrap().clone();
    // (1) хвост (пришедшие в t0 Check) выбран за bound.
    let tail_done = log.iter().filter(|(c, at, _)| *c == C::Check && *at == t0).map(|(_, at, w)| *at + *w).max();
    assert!(tail_done.is_some_and(|d| d - t0 <= bound), "хвост: {:?} > {bound:?}", tail_done.map(|d| d - t0));
    // (2) после хвоста: выдача Check по секундам — в пределах ±50 % спроса, ожидание ≤ grace + 50 мс.
    let from = t0 + bound;
    let mut per_s = [0.0; STEADY_S];
    for (c, at, w) in log.iter().filter(|(c, at, _)| *c == C::Check && *at >= from) {
        let s = (*at + *w - from).as_secs() as usize;
        if s < STEADY_S {
            per_s[s] += W as f64;
        }
        assert!(*w <= GRACE + Duration::from_millis(50), "{c:?} ждал {w:?}");
    }
    for (s, cps) in per_s.iter().enumerate() {
        assert!((0.5 * check..=1.5 * check).contains(cps), "секунда {s}: Check выдано {cps}/с при спросе {check}/с");
    }
    // (3) пробуждений не больше 3 на выдачу.
    let snap = pace.snapshot();
    assert!(snap.wakes <= 3 * snap.grants, "пробуждений {} на {} выдач", snap.wakes, snap.grants);
}
