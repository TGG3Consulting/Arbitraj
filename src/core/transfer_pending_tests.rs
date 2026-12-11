//! Файл: core/transfer_pending_tests.rs
//! Что делает: решение 516, тесты 8/9 и 11 проекта одной последовательной функцией (общая статика очереди): запрос по
//! шаблону адаптера (gateway/request_start.rs turn — тот же код, что у Binance history: замок держится на «HTTP»),
//! под tokio::time::pause:
//! - Queued со взятым замком (сон очереди), приход доказан → hand_off удаляет: замок свободен в том же шаге, отметка
//!   очереди прежняя (следующий ждёт ровно зазор от прежней отметки), запроса не было;
//! - Started, приход доказан → hand_off отдаёт в задачу: запрос завершён ровно один раз, следующий в очереди получает
//!   замок по концу HTTP, не дожидаясь вызывающего;
//! - Unknown (признаков нет) → hand_off отдаёт в задачу (как v1), Drop — обычный;
//! - проверка прихода дольше сна очереди → во вложенном select запрос опрашивается и стартует вовремя (Started).
//!
//! Зазор — venue.withdraw_history_min_ms [binance] = 6000 мс из настроек сервера 11.12.2026
//! (tests/data/credit_race_2026-12-11/settings.json).
//! Кто вызывает: cargo test. От чего зависит: transfer_pending.rs, gateway/request_start.rs.

use std::sync::LazyLock;
use std::sync::atomic::{AtomicUsize, Ordering::SeqCst};
use std::task::Waker;
use std::time::Duration;

use tokio::sync::{Mutex, Notify};
use tokio::time::Instant;

use super::*;
use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::gateway::request_start::turn;

/// Отметка очереди теста (как LAST_HISTORY адаптера).
static SLOT: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(|| Mutex::new(None));

/// Зазор очереди из записанных настроек 11.12.
fn gap() -> Duration {
    let rows: serde_json::Value = serde_json::from_str(include_str!(
        "../../tests/data/credit_race_2026-12-11/settings.json"
    ))
    .unwrap();
    let row = rows
        .as_array()
        .unwrap()
        .iter()
        .find(|r| r["name"] == "venue.withdraw_history_min_ms" && r["scope"] == "venue:binance")
        .unwrap();
    Duration::from_millis(row["value"].as_u64().unwrap())
}

/// Один опрос без пробуждения.
fn poll(p: &mut Pending) -> Poll<GatewayResult<Transfer>> {
    Pin::new(p).poll(&mut Context::from_waker(Waker::noop()))
}

/// Запрос по шаблону адаптера: очередь, затем «HTTP» (замок держится), который кончается по сигналу `http`.
fn request(http: Arc<Notify>, sent: Arc<AtomicUsize>) -> Pending {
    Pending::wrap(async move {
        let _slot = turn(&SLOT, gap()).await;
        sent.fetch_add(1, SeqCst);
        http.notified().await;
        Err(GatewayError::new(ErrorCode::Internal, None, "ответ"))
    })
}

#[tokio::test(start_paused = true)]
async fn queue_mark_decides_drop_or_hand_off() {
    let (gap, http) = (gap(), Arc::new(Notify::new()));
    let sent = Arc::new(AtomicUsize::new(0));
    drop(turn(&SLOT, gap).await);
    let t0 = Instant::now();

    // Queued со взятым замком: удалён, замок свободен сразу, отметка прежняя, запроса нет.
    let mut a = request(http.clone(), sent.clone());
    assert!(poll(&mut a).is_pending());
    assert_eq!(a.state(), State::Queued);
    assert!(hand_off(a).is_none());
    assert!(SLOT.try_lock().is_ok(), "замок освобождён в том же шаге");
    drop(turn(&SLOT, gap).await);
    assert_eq!(Instant::now() - t0, gap, "следующий — по прежней отметке");
    assert_eq!(sent.load(SeqCst), 0, "неначатый запрос не ушёл");

    // Started: в задачу; следующий получает замок по концу HTTP, не дожидаясь вызывающего.
    let mut b = request(http.clone(), sent.clone());
    assert!(poll(&mut b).is_pending());
    tokio::time::advance(gap).await;
    assert!(poll(&mut b).is_pending());
    assert_eq!(b.state(), State::Started);
    let began = Instant::now();
    let handed = hand_off(b).expect("начатый запрос — в задачу");
    let next = tokio::spawn(async move {
        drop(turn(&SLOT, gap).await);
        Instant::now()
    });
    tokio::task::yield_now().await;
    http.notify_one();
    assert!(handed.await.unwrap().is_err(), "ответ доведён");
    let at = next.await.unwrap();
    assert_eq!(at - began, gap, "очередь не ждала вызывающего");
    assert_eq!(sent.load(SeqCst), 1, "запрос ровно один");

    // Unknown: признаков нет — в задачу (как без признака), Drop — обычный.
    let mut c = Pending::wrap(std::future::pending::<GatewayResult<Transfer>>());
    assert!(poll(&mut c).is_pending());
    assert_eq!(c.state(), State::Unknown);
    hand_off(c).expect("Unknown — в задачу").abort();
    drop(Pending::wrap(
        std::future::pending::<GatewayResult<Transfer>>(),
    ));

    // Проверка прихода дольше сна очереди: запрос опрашивается вложенным select и стартует вовремя.
    let mut d = request(http.clone(), sent.clone());
    let check = tokio::time::sleep(gap * 2);
    tokio::select! {
        biased;
        _ = &mut d => panic!("ответа ещё нет"),
        _ = check => {}
    }
    assert_eq!(d.state(), State::Started);
    assert_eq!(
        d.timings().1,
        Some(gap.as_millis() as u64),
        "HTTP начат по расписанию"
    );
    http.notify_one();
    assert!(d.await.is_err());
    assert_eq!(sent.load(SeqCst), 2);
}
