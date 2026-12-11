//! Файл: gateway/request_start.rs
//! Что делает: решение 516 — признак «запрос к площадке начат» для вызывающего, который может бросить ожидание ответа
//! (гонка «ответ отправителя ↔ доказанный приход», core/transfer_race.rs). Три состояния:
//! - Unknown — адаптер признаков не ставит (или вызов вне `scope`): поведение как раньше;
//! - Queued — адаптер стоит в своей очереди «не чаще N» (замок или сон), запрос ещё не ушёл: будущее можно бросить —
//!   запроса не будет, отметка очереди не тронута;
//! - Started — отметка очереди записана, HTTP начат: будущее не бросается никогда, его доводят до конца.
//!
//! Started липкий: после него queued() состояние не понижает (несколько запросов в одном вызове).
//! Вне `scope` queued()/started() ничего не делают — все прочие вызовы адаптеров (поиск своего вывода, круг) прежние.
//! Кто вызывает: адаптеры с общей очередью истории выводов (venues/binance/transfers.rs history, venues/xt/transfers.rs
//! turn, venues/bingx/rate_block.rs spaced); core/transfer_race.rs (scope, Mark).
//! От чего зависит: tokio (task_local, Mutex, time).
//! Настройки: нет (зазор очереди передаёт адаптер из своей настройки).

use std::future::Future;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::sync::{Mutex, MutexGuard};
use tokio::task::futures::TaskLocalFuture;
use tokio::time::Instant;

/// Состояние запроса (см. шапку).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Unknown,
    Queued,
    Started,
}

/// Признак одного вызова площадки: состояние и моменты постановки в очередь и начала HTTP.
#[derive(Default)]
pub struct Mark {
    /// 0 — Unknown, 1 — Queued, 2 — Started (кодировка состояния, не параметр).
    state: AtomicU8,
    queued_at: OnceLock<Instant>,
    started_at: OnceLock<Instant>,
}

const QUEUED: u8 = 1;
const STARTED: u8 = 2;

tokio::task_local! {
    static MARK: Arc<Mark>;
}

/// Адаптер встал в очередь (до замка/сна). Вне `scope` — ничего. Ошибок нет.
pub fn queued() {
    let _ = MARK.try_with(|m| {
        if m.state.load(Ordering::Acquire) != STARTED {
            m.state.store(QUEUED, Ordering::Release);
            let _ = m.queued_at.set(Instant::now());
        }
    });
}

/// Адаптер записал отметку очереди и начинает HTTP. Вне `scope` — ничего. Ошибок нет.
pub fn started() {
    let _ = MARK.try_with(|m| {
        m.state.store(STARTED, Ordering::Release);
        let _ = m.started_at.set(Instant::now());
    });
}

/// Выполняет работу с признаком `m` (task_local живёт внутри будущего — переживает передачу в задачу tokio).
/// Принимает: признак, работу. Возвращает: будущее работы. Ошибок нет.
pub fn scope<F: Future>(m: Arc<Mark>, f: F) -> TaskLocalFuture<Arc<Mark>, F> {
    MARK.scope(m, f)
}

impl Mark {
    /// Текущее состояние. Ошибок нет.
    pub fn state(&self) -> State {
        match self.state.load(Ordering::Acquire) {
            QUEUED => State::Queued,
            STARTED => State::Started,
            _ => State::Unknown,
        }
    }

    /// Можно ли бросить будущее без запроса: только Queued. Ошибок нет.
    pub fn droppable(&self) -> bool {
        self.state() == State::Queued
    }

    /// Время в очереди, мс: от постановки до начала HTTP (не начат — до сейчас); None — в очередь не вставал.
    pub fn queue_ms(&self) -> Option<u64> {
        let q = *self.queued_at.get()?;
        let end = self.started_at.get().copied().unwrap_or_else(Instant::now);
        Some(end.saturating_duration_since(q).as_millis() as u64)
    }

    /// Сколько мс назад начат HTTP; None — не начат. Ошибок нет.
    pub fn http_ms(&self) -> Option<u64> {
        self.started_at
            .get()
            .map(|s| s.elapsed().as_millis() as u64)
    }
}

/// Очередь «не чаще gap» (общий шаблон Binance/XT): queued → замок → сон до (прошлая отметка + gap) → отметка = сейчас →
/// started. Отмена до отметки безопасна: отметка не тронута, состояние Queued. Между записью отметки и started() нет
/// await. Принимает: общую отметку адаптера, зазор. Возвращает: замок (держится, пока нужен адаптеру). Ошибок нет.
pub async fn turn(
    slot: &'static Mutex<Option<Instant>>,
    gap: Duration,
) -> MutexGuard<'static, Option<Instant>> {
    queued();
    let mut last = slot.lock().await;
    if let Some(at) = *last {
        tokio::time::sleep_until(at + gap).await;
    }
    *last = Some(Instant::now());
    started();
    last
}
