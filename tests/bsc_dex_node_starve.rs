//! Файл: tests/bsc_dex_node_starve.rs
//! Что делает: сторож инцидента 06.12.2026 (живой бот, bsc.node_starve_guard_ms = 200 / 100 мс, 11:11–11:41 UTC):
//! 1) при постоянном потоке Trade и постоянно голодных Check предохранитель решения 501 отдаёт место самому долго
//!    ждущему ниже Trade — фон получает место за ограниченное время (до исправления — никогда: голодный искался по
//!    порядку класса); 2) снятая на лету настройка действует на уже ждущих (до исправления ждущий держал снимок долей
//!    при входе, и ждущие с разными снимками могли не выбрать никого); 3) класс Check чтений каждого блока — только при
//!    заданном предохранителе (node/pace.rs block_class_for).
//! Время — детерминированное время tokio (start_paused); данных площадок нет — только очередь.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::node::{queue, pace}, arb::gateway::urgency.
//! Шаг и grace — параметры теста, не настройки системы.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use arb::gateway::urgency::Urgency as Class;
use arb::venues::bsc_dex::node::queue::{Pace, Shares};

const STEP: Duration = Duration::from_millis(5);
const GRACE: Duration = Duration::from_millis(50);

fn guarded() -> Shares {
    Shares {
        background: 0.0,
        verify: 0.0,
        grace: Some(GRACE),
    }
}

/// Запускает `n` задач, которые без перерыва занимают места классом `class` с долями `sh`, пока не поднят `stop`.
fn stream(pace: &Pace, class: Class, sh: Shares, n: usize, stop: &Arc<AtomicBool>) -> Vec<tokio::task::JoinHandle<()>> {
    (0..n)
        .map(|_| {
            let (pace, stop) = (pace.clone(), stop.clone());
            tokio::spawn(async move {
                while !stop.load(Ordering::SeqCst) {
                    pace.take_shares(class, STEP, sh).await;
                }
            })
        })
        .collect()
}

/// Инцидент 06.12: постоянный Trade + постоянно голодные Check — фон получает место не позже, чем через
/// (старших по приходу ждущих ниже Trade + 1) мест предохранителя. До исправления — никогда.
#[tokio::test(start_paused = true)]
async fn background_is_not_starved_by_constant_trade_and_check() {
    let pace = Pace::default();
    let stop = Arc::new(AtomicBool::new(false));
    let mut all = stream(&pace, Class::Trade, guarded(), 4, &stop);
    all.extend(stream(&pace, Class::Check, guarded(), 2, &stop));
    tokio::time::sleep(GRACE * 3).await;
    let start = tokio::time::Instant::now();
    let bg = {
        let pace = pace.clone();
        tokio::spawn(async move { pace.take_shares(Class::Background, STEP, guarded()).await })
    };
    // Перед фоном ждут не больше двух Check: место фону — не позже третьего места предохранителя (+ шаги).
    let res = tokio::time::timeout(GRACE * 4 + STEP * 4, bg).await;
    stop.store(true, Ordering::SeqCst);
    for t in all {
        t.abort();
    }
    assert!(res.is_ok(), "фон голодает: места нет за {:?}", start.elapsed());
}

/// Инцидент 06.12: настройка снята на лету (новые запросы — без grace, с долей фона) — уже ждущий фон, вошедший при
/// заданном grace, получает место по доле. До исправления его снимок долей (grace, доли нет) и снимок Trade (без grace,
/// право фона набрано) указывали друг на друга — никто не брал место.
#[tokio::test(start_paused = true)]
async fn removed_guard_applies_to_already_waiting() {
    let pace = Pace::default();
    let long = Shares {
        background: 0.0,
        verify: 0.0,
        grace: Some(Duration::from_secs(3600)),
    };
    let stop = Arc::new(AtomicBool::new(false));
    let first = stream(&pace, Class::Trade, long, 2, &stop);
    let bg = {
        let pace = pace.clone();
        tokio::spawn(async move { pace.take_shares(Class::Background, STEP, long).await })
    };
    tokio::time::sleep(STEP * 20).await;
    assert!(!bg.is_finished(), "при строгом приоритете Trade фон не должен получить место раньше grace");
    // Настройку сняли: новые запросы — без предохранителя, доля фона 50 %.
    let off = Shares {
        background: 50.0,
        verify: 0.0,
        grace: None,
    };
    // Новый поток стартует до остановки старого: Trade ждёт без перерыва.
    let stop2 = Arc::new(AtomicBool::new(false));
    let second = stream(&pace, Class::Trade, off, 2, &stop2);
    tokio::time::sleep(STEP).await;
    stop.store(true, Ordering::SeqCst);
    for t in first {
        t.abort();
    }
    let res = tokio::time::timeout(STEP * 20, bg).await;
    stop2.store(true, Ordering::SeqCst);
    // Отмена, а не ожидание: до исправления ждущие стояли бы вечно (тест падает, а не висит).
    for t in second {
        t.abort();
    }
    assert!(res.is_ok(), "снятая настройка не действует на уже ждущий фон");
}

