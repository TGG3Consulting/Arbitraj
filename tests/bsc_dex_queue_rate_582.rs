//! Файл: tests/bsc_dex_queue_rate_582.rs
//! Что делает: решение 582, Н2 критики реализации (суд: делать сейчас) — очередь узла при весе места w = 1 вызов и темпе
//! R ≥ 2000 вызовов/с (w / R < 1 мс — меньше разрешения таймера tokio «Sleep operates at millisecond granularity»,
//! docs.rs tokio::time::sleep) выдаёт больше 1000 мест/с: место начинается в плановый момент «свободно», не раньше
//! «сейчас − 1 мс» (node/queue.rs grant). Средний темп — R: за секунду мест не больше R + всплеск 1 мс. Без правки
//! выбранный спал до «свободно» с округлением до 1 мс — не больше ~1000 мест/с при любом R. Порядок выдачи не меняется
//! (T1 — tests/bsc_dex_queue_pick_582.rs). Темп 3000 — бот 8792 (queue_load_8792_1219.txt), 2000 — нижняя граница суда.
//! Время — детерминированное время tokio (start_paused). Проверено только тестами.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::node::queue, arb::gateway::urgency.

use std::time::Duration;

use arb::gateway::urgency::Urgency as C;
use arb::venues::bsc_dex::node::queue::{Dynamic, Pace, Shares};

/// Темп R, вызовов/с: выдача за 1 с — больше 1000 мест, не меньше 0,9·R и не больше R + R·1 мс + 1.
async fn rate_holds(rate: f64) {
    let pace = Pace::default();
    let dy = Dynamic { base_rps: rate, adapt: None, window: None };
    let sh = Shares::default();
    // Ждущих — на две секунды вперёд: очередь не пустеет за секунду замера.
    let all: Vec<_> = (0..(rate * 2.0) as usize)
        .map(|_| {
            let p = pace.clone();
            tokio::spawn(async move { p.take_calls(C::Check, 1, sh, dy).await })
        })
        .collect();
    tokio::time::sleep(Duration::from_secs(1)).await;
    let grants = pace.snapshot().grants as f64;
    for h in all {
        h.abort();
    }
    assert!(grants > 1000.0, "R {rate}: за 1 с выдано {grants} — потолок таймера 1 мс");
    assert!(grants >= 0.9 * rate, "R {rate}: выдано {grants} < 0,9·R");
    assert!(grants <= rate * 1.001 + 1.0, "R {rate}: выдано {grants} > R + всплеск 1 мс");
}

/// R = 2000 (нижняя граница суда).
#[tokio::test(start_paused = true)]
async fn w1_rate_2000_beats_timer_ceiling() {
    rate_holds(2000.0).await;
}

/// R = 3000 (темп бота 8792).
#[tokio::test(start_paused = true)]
async fn w1_rate_3000_beats_timer_ceiling() {
    rate_holds(3000.0).await;
}
