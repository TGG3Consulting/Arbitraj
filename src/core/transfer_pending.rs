//! Файл: core/transfer_pending.rs
//! Что делает: решение 516 — ожидание ответа отправителя о выводе (withdrawal_status_for) как будущее, которое гонка
//! (transfer_race.rs) опрашивает на месте, без задачи tokio, и умеет правильно отпустить:
//! - Queued (адаптер ещё в своей очереди, gateway/request_start.rs) — будущее просто удаляется: запроса нет, отметка
//!   очереди площадки не тронута, следующий в очереди получает слот по прежнему расписанию;
//! - Started (HTTP начат) — никогда не отменяется: hand_off отдаёт его в задачу tokio (ответ — фоновой сверке хеша,
//!   transfer_chain_hash.rs), а Drop без hand_off (отмена сделки) — тоже в задачу, ответ отбрасывается;
//! - Unknown (адаптер признаков не ставит) — hand_off отдаёт в задачу; Drop — обычный, как раньше.
//!
//! Кто вызывает: transfer_race.rs.
//! От чего зависит: gateway/request_start.rs (Mark), gateway/urgency.rs (класс сделки — внутрь будущего), контракт шлюза.
//! Настройки: нет.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};

use tokio::task::JoinHandle;

use crate::core::types::Transfer;
use crate::gateway::contract::Venue;
use crate::gateway::errors::GatewayResult;
use crate::gateway::request_start::{self, Mark, State};

type Fut = Pin<Box<dyn Future<Output = GatewayResult<Transfer>> + Send>>;

/// Ответ отправителя в задаче tokio (после hand_off) — его ждёт фоновая сверка хеша.
pub type Handed = JoinHandle<GatewayResult<Transfer>>;

/// Ожидание ответа отправителя о выводе с признаком «запрос начат».
pub struct Pending {
    fut: Option<Fut>,
    mark: Arc<Mark>,
}

impl Pending {
    /// Ожидание статуса вывода `created` у отправителя. Ничего не отправляет до первого опроса. Ошибок нет.
    pub fn new(gw: Arc<dyn Venue>, created: Transfer) -> Self {
        Self::wrap(async move { gw.withdrawal_status_for(&created).await })
    }

    /// Любой вызов площадки с признаком (класс сделки и признак — внутри будущего, переживают передачу в задачу).
    /// Принимает: будущее. Ошибок нет.
    pub(super) fn wrap<F>(fut: F) -> Self
    where
        F: Future<Output = GatewayResult<Transfer>> + Send + 'static,
    {
        let mark = Arc::new(Mark::default());
        let fut = request_start::scope(mark.clone(), crate::gateway::urgency::inherit(fut));
        Self {
            fut: Some(Box::pin(fut)),
            mark,
        }
    }

    /// Состояние запроса. Ошибок нет.
    pub fn state(&self) -> State {
        self.mark.state()
    }

    /// (мс в очереди площадки, мс с начала HTTP); None — неизвестно. Ошибок нет.
    pub fn timings(&self) -> (Option<u64>, Option<u64>) {
        (self.mark.queue_ms(), self.mark.http_ms())
    }
}

impl Future for Pending {
    type Output = GatewayResult<Transfer>;

    /// Опрос ответа; после готовности будущее удаляется (повторный опрос — Pending навсегда, не бывает).
    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let Some(f) = self.fut.as_mut() else {
            return Poll::Pending;
        };
        let r = std::task::ready!(f.as_mut().poll(cx));
        self.fut = None;
        Poll::Ready(r)
    }
}

impl Drop for Pending {
    /// Начатый и не завершённый запрос доводится в задаче tokio (ответ никто не ждёт); Queued/Unknown — обычный drop.
    /// Вне runtime (закрытие процесса) — обычный drop, как раньше.
    fn drop(&mut self) {
        if self.mark.state() == State::Started
            && let (Some(f), Ok(h)) = (self.fut.take(), tokio::runtime::Handle::try_current())
        {
            h.spawn(f);
        }
    }
}

/// Решение после доказанного прихода — синхронно, без await (между решением и опросом владельцем нет простоя):
/// Queued — удалить (запроса нет); Started/Unknown — в задачу tokio. Принимает: ожидание. Возвращает: задачу или None.
pub fn hand_off(pending: Pending) -> Option<Handed> {
    match pending.state() {
        State::Queued => None,
        State::Started | State::Unknown => Some(tokio::spawn(pending)),
    }
}

/// Текст времён запроса для журнала: «; очередь Q мс, HTTP H мс» (неизвестное — пропускается). Ошибок нет.
pub fn timing_text((queue, http): (Option<u64>, Option<u64>)) -> String {
    let mut s = String::new();
    if let Some(q) = queue {
        s.push_str(&format!("; очередь {q} мс"));
    }
    if let Some(h) = http {
        s.push_str(&format!("; HTTP {h} мс"));
    }
    s
}

#[cfg(test)]
#[path = "transfer_pending_tests.rs"]
mod tests;
