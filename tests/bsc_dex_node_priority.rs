//! Файл: tests/bsc_dex_node_priority.rs
//! Что делает: очередь узла со срочностью (решение 61, node/queue.rs, gateway/urgency.rs): освободившееся место получает
//! сделка, потом проверка, потом котировка, потом фон — независимо от порядка прихода; фон не голодает при доле
//! bsc.node_background_share_pct; отменённый ждущий не задерживает очередь; класс
//! задачи — из scope. И откат «срок транзакции вышел» узнаётся по селектору 0x5bf6f916 — он записан в живом журнале
//! Тиграна 2026-10-24 («шаг 4 пробной покупки откатился … 0x5bf6f916», GTAI, XRP).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::node::queue, arb::gateway::urgency, arb::venues::bsc_dex::exec::ur.
//! Шаг очереди — параметр теста (50 мс настоящего времени), не настройка системы.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use alloy::sol_types::SolError;
use arb::gateway::urgency::{self as priority, Urgency as Class};
use arb::venues::bsc_dex::exec::ur;
use arb::venues::bsc_dex::node::queue::Pace;

const STEP: Duration = Duration::from_millis(50);

/// Запускает ждущего с классом и записывает, когда он получил место.
fn waiter(pace: &Pace, class: Class, done: &Arc<Mutex<Vec<Class>>>) -> tokio::task::JoinHandle<()> {
    let (pace, done) = (pace.clone(), done.clone());
    tokio::spawn(async move {
        pace.take(class, STEP, 0.0).await;
        done.lock().unwrap().push(class);
    })
}

#[tokio::test]
async fn freed_slot_goes_to_trade_then_check_then_background() {
    let pace = Pace::default();
    // Очередь занята фоновым запросом.
    pace.take(Class::Background, STEP, 0.0).await;
    let done = Arc::new(Mutex::new(Vec::new()));
    // Приходят в обратном порядке срочности.
    let tasks = [
        waiter(&pace, Class::Background, &done),
        waiter(&pace, Class::Quote, &done),
        waiter(&pace, Class::Check, &done),
        waiter(&pace, Class::Trade, &done),
    ];
    for t in tasks {
        t.await.unwrap();
    }
    assert_eq!(
        *done.lock().unwrap(),
        vec![Class::Trade, Class::Check, Class::Quote, Class::Background]
    );
}

#[tokio::test]
async fn same_class_keeps_arrival_order_and_respects_pace() {
    let pace = Pace::default();
    let start = tokio::time::Instant::now();
    pace.take(Class::Check, STEP, 0.0).await;
    pace.take(Class::Check, STEP, 0.0).await;
    pace.take(Class::Check, STEP, 0.0).await;
    // Три места по шагу: третье — не раньше чем через два шага.
    assert!(start.elapsed() >= STEP * 2);
}

#[tokio::test]
async fn cancelled_waiter_leaves_queue() {
    let pace = Pace::default();
    pace.take(Class::Background, STEP, 0.0).await;
    let done = Arc::new(Mutex::new(Vec::new()));
    let trade = waiter(&pace, Class::Trade, &done);
    tokio::task::yield_now().await;
    trade.abort();
    let _ = trade.await;
    // Отменённый ждущий остался бы первым в очереди навсегда — фоновый не дождался бы места.
    let bg = waiter(&pace, Class::Background, &done);
    tokio::time::timeout(STEP * 4, bg)
        .await
        .expect("отменённый ждущий держит очередь")
        .unwrap();
    assert_eq!(*done.lock().unwrap(), vec![Class::Background]);
}

#[tokio::test]
async fn class_comes_from_scope_default_background() {
    assert_eq!(priority::current(), Class::Background);
    let inner = priority::scope(Class::Trade, async { priority::current() }).await;
    assert_eq!(inner, Class::Trade);
}

#[test]
fn deadline_revert_is_recognised_by_recorded_selector() {
    let sel = ur::IUniversalRouter::TransactionDeadlinePassed::SELECTOR;
    assert_eq!(alloy_primitives::hex::encode(sel), "5bf6f916");
    assert!(ur::deadline_passed(&sel, ""));
    // Узел может отдать данные отката только текстом ошибки.
    assert!(ur::deadline_passed(&[], "execution reverted: 0x5bf6f916"));
    assert!(!ur::deadline_passed(
        &[0x08, 0xc3, 0x79, 0xa0],
        "execution reverted"
    ));
}

/// Поток котировок не даёт фону ни одного места при строгом порядке, а с долей фона 25 % фон получает каждое
/// четвёртое место (3 котировки : 1 фон), пока ждёт.
async fn background_slots(share: f64) -> (usize, usize) {
    let pace = Pace::default();
    let step = Duration::from_millis(5);
    pace.take(Class::Quote, step, share).await;
    let done = Arc::new(Mutex::new(Vec::new()));
    let mut tasks = vec![];
    for _ in 0..4 {
        let (pace, done) = (pace.clone(), done.clone());
        tasks.push(tokio::spawn(async move {
            pace.take(Class::Background, step, share).await;
            done.lock().unwrap().push(Class::Background);
        }));
    }
    for _ in 0..12 {
        let (pace, done) = (pace.clone(), done.clone());
        tasks.push(tokio::spawn(async move {
            pace.take(Class::Quote, step, share).await;
            done.lock().unwrap().push(Class::Quote);
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    let order = done.lock().unwrap().clone();
    // Сколько мест фона среди первых 12 отданных.
    let first = &order[..12];
    (
        first.iter().filter(|c| **c == Class::Background).count(),
        order.len(),
    )
}

#[tokio::test]
async fn background_is_starved_without_share_and_gets_share_with_it() {
    assert_eq!(background_slots(0.0).await, (0, 16));
    assert_eq!(background_slots(25.0).await, (3, 16));
}

/// Решение 501 (Р22): при заданном предохранителе (grace) ждущий Trade получает место раньше фона даже при набранном
/// праве доли; без grace — доля фона как раньше (решение 61).
#[tokio::test]
async fn trade_first_with_guard_even_when_share_credit_is_due() {
    use arb::venues::bsc_dex::node::queue::Shares;
    let step = Duration::from_millis(5);
    let sh = Shares {
        background: 100.0,
        verify: 0.0,
        grace: Some(Duration::from_secs(10)),
    };
    let pace = Pace::default();
    pace.take_shares(Class::Quote, step, sh).await;
    let done = Arc::new(Mutex::new(Vec::new()));
    let mut tasks = vec![];
    for class in [Class::Background, Class::Trade] {
        let (pace, done) = (pace.clone(), done.clone());
        tasks.push(tokio::spawn(async move {
            pace.take_shares(class, step, sh).await;
            done.lock().unwrap().push(class);
        }));
        tokio::task::yield_now().await;
    }
    for t in tasks {
        t.await.unwrap();
    }
    assert_eq!(*done.lock().unwrap(), vec![Class::Trade, Class::Background]);
}

/// Решение 501 (Р22): предохранитель — фон, ждущий не меньше grace, получает место при непрерывном потоке Trade.
#[tokio::test(start_paused = true)]
async fn starved_background_gets_slot_after_grace() {
    use arb::venues::bsc_dex::node::queue::Shares;
    let step = Duration::from_millis(5);
    let grace = Duration::from_millis(50);
    let sh = Shares {
        background: 0.0,
        verify: 0.0,
        grace: Some(grace),
    };
    let pace = Pace::default();
    let start = tokio::time::Instant::now();
    let bg = {
        let pace = pace.clone();
        tokio::spawn(async move {
            pace.take_shares(Class::Background, step, sh).await;
            start.elapsed()
        })
    };
    // Непрерывный поток Trade на 1 с.
    let mut trades = vec![];
    for _ in 0..200 {
        let pace = pace.clone();
        trades.push(tokio::spawn(async move {
            pace.take_shares(Class::Trade, step, sh).await
        }));
    }
    let waited = bg.await.unwrap();
    assert!(waited <= grace + step * 2, "фон ждал {waited:?}");
    for t in trades {
        t.await.unwrap();
    }
}

/// Решение 501 (Р22) на ЗАПИСАННОМ окне инцидента 04.12.2026 22:39:57–22:48:57 (tests/data/node_queue_2026-12-04):
/// запросы ордеров (trade.csv, равномерно по длительности ордера) и чтение каждого блока (blocks.csv, блоки одной
/// секунды — равномерно внутри секунды), темп bsc.node_http_rps = 500, доля фона 25 % (значения сервера),
/// предохранитель 200 мс (совет PRIORITY-design.md §7.2). Проверки: чтение блока (класс Check) ждёт не дольше
/// grace + 2 шага; сумма ожидания ордера — медиана не выше записанной в этом окне. Неполнота: вес пачки фона в записях
/// нет — чтение блока считается одним вызовом.
#[tokio::test(start_paused = true)]
async fn recorded_incident_window_keeps_trade_and_block_reads_bounded() {
    use arb::venues::bsc_dex::node::queue::Shares;
    let blocks = include_str!("data/node_queue_2026-12-04/blocks.csv");
    let trades = include_str!("data/node_queue_2026-12-04/trade.csv");
    let step = Duration::from_secs_f64(1.0 / 500.0);
    let grace = Duration::from_millis(200);
    let sh = Shares {
        background: 25.0,
        verify: 0.0,
        grace: Some(grace),
    };
    let rows: Vec<(u64, f64)> = blocks
        .lines()
        .skip(1)
        .map(|l| {
            let (n, t) = l.split_once(',').unwrap();
            (n.parse().unwrap(), t.parse::<f64>().unwrap())
        })
        .collect();
    let t0 = rows[0].1;
    // Блоки одной секунды — равномерно внутри неё.
    let mut times: Vec<f64> = Vec::new();
    let mut i = 0;
    while i < rows.len() {
        let j = rows[i..].iter().take_while(|r| r.1 == rows[i].1).count();
        for k in 0..j {
            times.push(rows[i].1 - t0 + k as f64 / j as f64);
        }
        i += j;
    }
    let mut orders: Vec<(f64, f64, usize, f64)> = Vec::new();
    for l in trades.lines().skip(1) {
        let c: Vec<&str> = l.split(',').collect();
        let at = chrono::DateTime::parse_from_rfc3339(c[0])
            .unwrap()
            .timestamp_micros() as f64
            / 1e6;
        orders.push((
            at - t0,
            c[1].parse().unwrap(),
            c[2].parse().unwrap(),
            c[3].parse().unwrap(),
        ));
    }
    let pace = Pace::default();
    let start = tokio::time::Instant::now();
    let mut block_jobs = vec![];
    for t in times {
        let pace = pace.clone();
        block_jobs.push(tokio::spawn(async move {
            tokio::time::sleep_until(start + Duration::from_secs_f64(t)).await;
            let s = tokio::time::Instant::now();
            pace.take_shares(Class::Check, step, sh).await;
            s.elapsed()
        }));
    }
    let mut order_jobs = vec![];
    for (at, total_ms, n, _) in orders.iter().cloned() {
        let pace = pace.clone();
        order_jobs.push(tokio::spawn(async move {
            let mut waited = Duration::ZERO;
            for k in 0..n {
                let off = at.max(0.0) + total_ms / 1000.0 * k as f64 / n as f64;
                tokio::time::sleep_until(start + Duration::from_secs_f64(off)).await;
                let s = tokio::time::Instant::now();
                pace.take_shares(Class::Trade, step, sh).await;
                waited += s.elapsed();
            }
            waited
        }));
    }
    let mut worst_block = Duration::ZERO;
    for j in block_jobs {
        worst_block = worst_block.max(j.await.unwrap());
    }
    let mut sim: Vec<f64> = Vec::new();
    for j in order_jobs {
        sim.push(j.await.unwrap().as_secs_f64() * 1000.0);
    }
    let median = |mut v: Vec<f64>| {
        v.sort_by(|a, b| a.partial_cmp(b).unwrap());
        v[v.len() / 2]
    };
    let recorded = median(orders.iter().map(|o| o.3).collect());
    assert!(
        worst_block <= grace + step * 2,
        "чтение блока ждало {worst_block:?}"
    );
    assert!(
        median(sim.clone()) <= recorded,
        "очередь ордера {} > записанной {recorded}",
        median(sim)
    );
}
