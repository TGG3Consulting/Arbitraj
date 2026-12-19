//! Файл: tests/bsc_dex_queue_live_582.rs
//! Что делает: решение 582, тесты T2 и T3 — живость очереди узла без стада (node/queue.rs, queue_bell.rs, queue_pick.rs).
//! T2: спрос по классам — живая запись node.queue_load бота Ethereum 8792 (tests/data/calcstop_582/
//! queue_load_8792_1219.txt, строки 12:43:03 и 12:50:03; темп, grace и окно — из шапки записи), доля фона 25 — факт
//! настроек 8792 (calcstop/facts.md). Старт — хвост N = 5·10³ ждущих ниже Trade по долям спроса строки (N — оценка по
//! Литтлу, гипотеза), поток приходов — по спросу строки. Проверки: (1) хвост выбран за ≤ N·w / (R − λ) + 50 мс (λ — весь
//! спрос строки: поток делит темп с хвостом); (2) после хвоста ожидание Check и Quote ≤ grace + 50 мс; (3) пробуждений не
//! больше 3 на выдачу (до 582 — каждый ждущий на каждую выдачу).
//! Вес w = 3 вызова (гипотеза: запись даёт вызовы/с, не вес): время места w / R = 1 мс — разрешение таймера tokio
//! («Sleep operates at millisecond granularity», docs.rs tokio::time::sleep); при w / R < 1 мс тест мерил бы таймер, а не
//! очередь (выбранный спит до «свободно» с округлением вверх до 1 мс — не больше 1000 выдач/с; замечание в TASKS 582).
//! T3 (Б1 критика): Trade + два голодных ниже Trade, тяжёлое место (свободно позже last_starve + grace — как после
//! паузы 429), новых приходов нет — все получают место (до 582 это прикрывало стадо).
//! Время — детерминированное время tokio (start_paused). Проверено только тестами: следов очереди до 582 нет.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::node::queue, arb::gateway::urgency, tests/data/calcstop_582.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use arb::gateway::urgency::Urgency as C;
use arb::venues::bsc_dex::node::queue::{Dynamic, Pace, Shares};
use tokio::time::Instant;

/// Классы по порядку записи node.queue_load.
const CLASSES: [(&str, C); 5] = [("Tr", C::Trade), ("Ch", C::Check), ("Qu", C::Quote), ("Bg", C::Background), ("Ve", C::Verify)];
/// Доля фона бота 8792 (bsc.node_background_share_pct = 25, calcstop/facts.md).
const BG_SHARE: f64 = 25.0;
/// Хвост ждущих на старте (гипотеза: оценка по Литтлу 10³–4·10³ с запасом).
const TAIL: usize = 5_000;
/// Вес места, вызовов (гипотеза, см. шапку).
const W: usize = 3;

/// Запись node.queue_load 8792.
fn record() -> String {
    let p = format!("{}/tests/data/calcstop_582/queue_load_8792_1219.txt", env!("CARGO_MANIFEST_DIR"));
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("не читается {p}: {e}"))
}

/// Число после метки в шапке записи («Темп 3000/с», «guard 200», «окно 2000»).
fn head_num(text: &str, mark: &str) -> f64 {
    let rest = &text[text.find(mark).unwrap_or_else(|| panic!("в шапке нет «{mark}»")) + mark.len()..];
    let num: String = rest.trim_start().chars().take_while(|c| c.is_ascii_digit()).collect();
    num.parse().unwrap_or_else(|e| panic!("«{mark}»: {e}"))
}

/// Спрос строки записи по классам, вызовов/с (первое число «спрос/выдано/ср./макс.»).
fn demand(text: &str, time: &str) -> [f64; 5] {
    let line = text.lines().find(|l| l.starts_with(time)).unwrap_or_else(|| panic!("нет строки {time}"));
    let toks: Vec<&str> = line.split_whitespace().collect();
    CLASSES.map(|(name, _)| {
        let at = toks.iter().position(|t| *t == name).unwrap_or_else(|| panic!("{time}: нет {name}"));
        toks[at + 1].split('/').next().and_then(|v| v.parse().ok()).unwrap_or_else(|| panic!("{time}: {name}"))
    })
}

/// T2 на строке записи. Принимает: время строки.
async fn live(time: &str) {
    let text = record();
    let d = demand(&text, time);
    let rate = head_num(&text, "Темп");
    let grace = Duration::from_millis(head_num(&text, "guard") as u64);
    let window = Duration::from_millis(head_num(&text, "окно") as u64);
    let sh = Shares { background: BG_SHARE, verify: 0.0, grace: Some(grace) };
    let dy = Dynamic { base_rps: rate, adapt: None, window: Some(window) };
    let pace = Pace::default();
    let t0 = Instant::now();
    // Хвост ниже Trade — по долям спроса строки (детерминированно: доля k / N).
    let below: f64 = d[1..].iter().sum();
    let mut tail = Vec::with_capacity(TAIL);
    for k in 0..TAIL {
        let mut acc = 0.0;
        let pos = (k as f64 + 0.5) / TAIL as f64 * below;
        let i = (1..5).find(|i| { acc += d[*i]; pos < acc }).unwrap_or(4);
        let p = pace.clone();
        let class = CLASSES[i].1;
        tail.push(tokio::spawn(async move {
            p.take_calls(class, W, sh, dy).await;
            Instant::now()
        }));
    }
    // Поток приходов по спросу строки: класс i — запрос каждые W / спрос секунд.
    let stop = Arc::new(AtomicBool::new(false));
    let waits: Arc<Mutex<Vec<(C, Instant, Duration)>>> = Arc::default();
    let mut gens = vec![];
    for (i, (_, class)) in CLASSES.iter().enumerate().filter(|(i, _)| d[*i] > 0.0) {
        let (p, stop, waits, class) = (pace.clone(), stop.clone(), waits.clone(), *class);
        let every = Duration::from_secs_f64(W as f64 / d[i]);
        gens.push(tokio::spawn(async move {
            let mut tick = tokio::time::interval(every);
            while !stop.load(Ordering::SeqCst) {
                tick.tick().await;
                let (p, waits) = (p.clone(), waits.clone());
                tokio::spawn(async move {
                    let at = Instant::now();
                    p.take_calls(class, W, sh, dy).await;
                    waits.lock().unwrap().push((class, at, at.elapsed()));
                });
            }
        }));
    }
    let mut drained = t0;
    for h in tail {
        drained = drained.max(h.await.expect("ждущий хвоста"));
    }
    let lambda: f64 = d.iter().sum();
    let bound = Duration::from_secs_f64(TAIL as f64 * W as f64 / (rate - lambda)) + Duration::from_millis(50);
    assert!(drained - t0 <= bound, "{time}: хвост выбран за {:?} > {bound:?}", drained - t0);
    tokio::time::sleep(Duration::from_secs(2)).await;
    stop.store(true, Ordering::SeqCst);
    for g in gens {
        g.abort();
    }
    let after: Vec<Duration> = waits
        .lock()
        .unwrap()
        .iter()
        .filter(|(c, at, _)| matches!(c, C::Check | C::Quote) && *at > drained)
        .map(|x| x.2)
        .collect();
    let worst = after.iter().max().copied().unwrap_or_default();
    assert!(worst <= grace + Duration::from_millis(50), "{time}: после хвоста Check/Quote ждали {worst:?}");
    let s = pace.snapshot();
    assert!(s.grants as usize >= TAIL, "{time}: выдано {}", s.grants);
    assert!(s.wakes <= 3 * s.grants, "{time}: пробуждений {} на {} выдач", s.wakes, s.grants);
}

/// T2: строка 12:43:03 (спрос ниже Trade мал, Check и Quote ждали десятки секунд).
#[tokio::test(start_paused = true)]
async fn tail_and_flow_1243() {
    live("12:43:03").await;
}

/// T2: строка 12:50:03 (самый большой спрос записи: Check 311,6 вызовов/с).
#[tokio::test(start_paused = true)]
async fn tail_and_flow_1250() {
    live("12:50:03").await;
}

/// T3 (Б1): Trade + два голодных ниже Trade, тяжёлое место, без новых приходов — все трое получают место.
#[tokio::test(start_paused = true)]
async fn guard_without_arrivals_gives_everyone_a_place() {
    const STEP: Duration = Duration::from_secs(1);
    const GRACE: Duration = Duration::from_millis(200);
    let sh = Shares { background: 0.0, verify: 0.0, grace: Some(GRACE) };
    let pace = Pace::default();
    // Место занято на STEP — дальше ждут Z (Check, старше), Y (Quote), T (Trade).
    pace.take_shares(C::Background, STEP, sh).await;
    let mut all = vec![];
    for class in [C::Check, C::Quote, C::Trade] {
        let p = pace.clone();
        all.push(tokio::spawn(async move { p.take_shares(class, STEP, sh).await }));
        tokio::task::yield_now().await;
    }
    // Z получает место предохранителя в STEP (last_starve = STEP), следующее место свободно в 2·STEP — позже
    // last_starve + grace: Trade просыпается по смене выбора, Y выбран, а сам его никто не будит (сценарий Б1).
    let done = tokio::time::timeout(STEP * 4, async {
        for h in all {
            h.await.expect("ждущий");
        }
    })
    .await;
    assert!(done.is_ok(), "очередь встала без новых приходов (Б1)");
}
