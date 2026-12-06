//! Файл: tests/bsc_dex_class_inherit.rs
//! Что делает: решение 502 (инцидент KOR 06.12.2026) — задача «approve заранее», запущенная tokio::spawn из задачи
//! сделки (класс Trade) через urgency::inherit, получает место в очереди узла (node/queue.rs) раньше ждущего фона при
//! постоянном потоке проверок (Check, как чтения каждого блока pools/per_block.rs). Без inherit та же задача идёт
//! Background — контрольная проверка того, что класс задачей tokio не наследуется.
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::node::queue (Pace), arb::gateway::urgency. Время tokio — детерминированное
//! (start_paused); данных площадок нет — проверяется только очередь мест.
//! Шаг очереди и доля фона — параметры теста, не настройки системы.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use arb::gateway::urgency::{self, Urgency};
use arb::venues::bsc_dex::node::queue::{Pace, Shares};

const STEP: Duration = Duration::from_millis(200);
const SHARES: Shares = Shares {
    background: 25.0,
    verify: 0.0,
    grace: None,
};

/// Постоянный поток Check: `n` ждущих, каждый по выходе записывается. Ошибок нет.
fn checks(pace: &Pace, n: usize, done: &Arc<Mutex<Vec<&'static str>>>) {
    for _ in 0..n {
        let (p, d) = (pace.clone(), done.clone());
        tokio::spawn(async move {
            p.take_shares(Urgency::Check, STEP, SHARES).await;
            d.lock().unwrap().push("check");
        });
    }
}

/// Сценарий: очередь занята, ждут фон и поток Check; из задачи Trade запускается «approve заранее» (с inherit или
/// без). Возвращает: порядок получения мест.
async fn run(inherit: bool) -> Vec<&'static str> {
    let pace = Pace::default();
    pace.take_shares(Urgency::Background, STEP, SHARES).await;
    let done = Arc::new(Mutex::new(Vec::new()));
    let (p, d) = (pace.clone(), done.clone());
    let bg = tokio::spawn(async move {
        p.take_shares(Urgency::Background, STEP, SHARES).await;
        d.lock().unwrap().push("background");
    });
    tokio::task::yield_now().await;
    checks(&pace, 20, &done);
    tokio::task::yield_now().await;
    let (p, d) = (pace.clone(), done.clone());
    // Родитель (задача сделки) запускает задачу и ждёт её итога в своём классе.
    urgency::scope(Urgency::Trade, async move {
        let work = async move {
            p.take_shares(urgency::current(), STEP, SHARES).await;
            d.lock().unwrap().push("approve");
        };
        let job = if inherit {
            tokio::spawn(urgency::inherit(work))
        } else {
            tokio::spawn(work)
        };
        job.await.unwrap();
    })
    .await;
    bg.await.unwrap();
    std::mem::take(&mut *done.lock().unwrap())
}

#[tokio::test(start_paused = true)]
async fn preapprove_spawned_from_trade_goes_before_background() {
    let order = run(true).await;
    let pos = |w| order.iter().position(|x| *x == w).unwrap();
    // Trade — первое же освободившееся место, раньше фона и всех Check.
    assert_eq!(order[0], "approve", "{order:?}");
    assert!(pos("approve") < pos("background"), "{order:?}");
}

#[tokio::test(start_paused = true)]
async fn without_inherit_spawned_task_is_background() {
    let order = run(false).await;
    let pos = |w| order.iter().position(|x| *x == w).unwrap();
    // Класс не унаследован: задача — Background, пришла после фона — получает место после него (FIFO класса),
    // за долей 25 % при постоянном Check.
    assert!(pos("approve") > pos("background"), "{order:?}");
    assert!(pos("approve") > 1, "{order:?}");
}
