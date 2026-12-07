//! Файл: tests/bsc_dex_node_dynamic.rs
//! Что делает: сторож решения 503 (динамическая очередь узла): (1) при постоянном потоке Trade + Check с делёжом по
//! спросу Quote, Background и Verify получают место за ограниченное время; (2) темп растёт при здоровом узле и
//! спросе выше темпа и падает при росте времени ответа; (3) смена темпа на лету действует на уже ждущих.
//! Время — детерминированное время tokio (start_paused); данных площадок нет — только очередь.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::node::{queue, pace_adapt}, arb::gateway::urgency.
//! Числа — параметры теста, не настройки системы.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use arb::gateway::urgency::Urgency as Class;
use arb::venues::bsc_dex::node::pace_adapt::Adapt;
use arb::venues::bsc_dex::node::queue::{Dynamic, Pace, Shares};

const GRACE: Duration = Duration::from_millis(50);

fn guarded() -> Shares {
    Shares { background: 0.0, verify: 0.0, grace: Some(GRACE) }
}

fn fixed(rps: f64, window: Option<Duration>) -> Dynamic {
    Dynamic { base_rps: rps, adapt: None, window }
}

/// `n` задач без перерыва занимают места классом `class`, пока не поднят `stop`.
fn stream(pace: &Pace, class: Class, sh: Shares, d: Dynamic, n: usize, stop: &Arc<AtomicBool>) -> Vec<tokio::task::JoinHandle<()>> {
    (0..n)
        .map(|_| {
            let (pace, stop) = (pace.clone(), stop.clone());
            tokio::spawn(async move {
                while !stop.load(Ordering::SeqCst) {
                    pace.take_calls(class, 1, sh, d).await;
                }
            })
        })
        .collect()
}

/// (1) Постоянный Trade и Check, делёж по спросу — Quote, Background и Verify получают место: никто не голодает.
#[tokio::test(start_paused = true)]
async fn no_starvation_with_constant_trade_and_check() {
    let pace = Pace::default();
    let d = fixed(200.0, Some(Duration::from_secs(1)));
    let stop = Arc::new(AtomicBool::new(false));
    let mut all = stream(&pace, Class::Trade, guarded(), d, 4, &stop);
    all.extend(stream(&pace, Class::Check, guarded(), d, 2, &stop));
    tokio::time::sleep(GRACE * 3).await;
    let low: Vec<_> = [Class::Quote, Class::Background, Class::Verify]
        .into_iter()
        .map(|c| {
            let pace = pace.clone();
            tokio::spawn(async move { pace.take_calls(c, 1, guarded(), d).await })
        })
        .collect();
    // Перед каждым — не больше двух Check и двух других младших: по месту предохранителя за grace.
    let res = tokio::time::timeout(GRACE * 8, futures_util::future::join_all(low)).await;
    stop.store(true, Ordering::SeqCst);
    all.iter().for_each(|t| t.abort());
    assert!(res.is_ok(), "младший класс голодает при постоянном Trade + Check");
}

/// (2) Узел здоров и спрос выше темпа — темп растёт до верхнего предела; время ответа выше нормы — падает до нижнего.
#[tokio::test(start_paused = true)]
async fn rate_follows_node_health() {
    let pace = Pace::default();
    let adapt = Adapt {
        min: 50.0,
        max: 400.0,
        step: 50.0,
        period: Duration::from_millis(100),
        latency_norm: Duration::from_millis(10),
        age_norm: Some(1000),
    };
    let d = Dynamic { base_rps: 100.0, adapt: Some(adapt), window: None };
    let stop = Arc::new(AtomicBool::new(false));
    let all = stream(&pace, Class::Background, Shares::default(), d, 3, &stop);
    tokio::time::sleep(Duration::from_millis(5)).await;
    assert_eq!(pace.rate(), 100.0, "старт — bsc.node_http_rps");
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(pace.rate(), 400.0, "здоровый узел со спросом — темп до верхнего предела");
    let sick = {
        let pace = pace.clone();
        tokio::spawn(async move {
            loop {
                pace.note_latency(Duration::from_millis(500));
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(pace.rate(), 50.0, "время ответа выше нормы — темп до нижнего предела");
    sick.abort();
    // Возраст головы выше нормы — тоже нездоров (с верхней точки темп не растёт).
    tokio::time::sleep(Duration::from_secs(1)).await;
    let healed = pace.rate();
    assert!(healed > 50.0, "узел снова здоров — темп растёт");
    let old = {
        let pace = pace.clone();
        tokio::spawn(async move {
            loop {
                pace.note_head_age(5000);
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    };
    tokio::time::sleep(Duration::from_secs(1)).await;
    assert_eq!(pace.rate(), 50.0, "возраст головы выше нормы — темп падает");
    old.abort();
    stop.store(true, Ordering::SeqCst);
    all.iter().for_each(|t| t.abort());
}

/// (3) Ждущий вошёл при темпе 1 вызов/с (ждать бы 1 с); темп поднят на лету до 1000 — он получает место сразу.
#[tokio::test(start_paused = true)]
async fn rate_change_applies_to_waiting() {
    let pace = Pace::default();
    pace.take_calls(Class::Background, 1, Shares::default(), fixed(1.0, None)).await;
    let start = tokio::time::Instant::now();
    let waiter = {
        let pace = pace.clone();
        tokio::spawn(async move { pace.take_calls(Class::Background, 1, Shares::default(), fixed(1.0, None)).await })
    };
    tokio::time::sleep(Duration::from_millis(10)).await;
    pace.take_calls(Class::Trade, 1, Shares::default(), fixed(1000.0, None)).await;
    let res = tokio::time::timeout(Duration::from_millis(50), waiter).await;
    assert!(res.is_ok(), "смена темпа не дошла до ждущего: {:?}", start.elapsed());
}
