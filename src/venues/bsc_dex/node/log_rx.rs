//! Файл: venues/bsc_dex/node/log_rx.rs
//! Что делает: приёмник уведомлений подписки (Sub.rx — ws.rs, receipts_handle.rs) со счётом подтверждений ленты
//! квитанций (решение 570, этап 2б DEX ↔ DEX; суд по review-2b «Перепроверка 2», С-2б-3 п. 1):
//! - для подписки WebSocket — прежний приёмник tokio без счёта (поведение то же);
//! - для подписки ленты квитанций — общий счётчик ленты «отправлено подпискам, но не забрано читателями»
//!   (Unread): лента прибавляет число логов ДО отправки (send), читатель списывает лог, когда возвращается за
//!   следующим (recv / try_recv) — то есть забрал и передал дальше прошлый; снятый приёмник списывает свой остаток
//!   (закрыт — новые отправки не проходят и списываются лентой). Ноль — все читатели забрали всё разосланное.
//!
//! Последователь вселенной (receipts_idle.rs) не начинает блок, пока счётчик рыночной ленты не ноль.
//! Кто вызывает: node/ws.rs, node/receipts_handle.rs (Sub), node/receipts.rs и receipts_index.rs (send), читатели
//! подписок (pools/group.rs, created.rs, fee_watch.rs, ekubo_hub.rs, universe_watch.rs, wallet/events.rs,
//! connection.rs) — прежними recv / try_recv.
//! От чего зависит: tokio (mpsc).
//! Настройки: нет.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use serde_json::Value;
use serde_json::value::RawValue;
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender, error::TryRecvError};

/// Счётчик ленты: логи, отправленные подпискам и ещё не забранные читателями (+1 на время раздачи рынку —
/// receipts_follow.rs). Дешёво клонируется.
pub type Unread = Arc<AtomicUsize>;

/// Приёмник подписки (см. шапку).
pub struct LogRx {
    rx: UnboundedReceiver<Box<RawValue>>,
    /// Счётчик ленты квитанций; None — подписка WebSocket.
    unread: Option<Unread>,
    /// Отдан читателю и ещё не подтверждён (0 или 1).
    held: usize,
}

impl From<UnboundedReceiver<Box<RawValue>>> for LogRx {
    /// Приёмник без счёта (WebSocket). Ошибок нет.
    fn from(rx: UnboundedReceiver<Box<RawValue>>) -> LogRx {
        LogRx { rx, unread: None, held: 0 }
    }
}

impl LogRx {
    /// Приёмник ленты квитанций со счётчиком `unread`. Ошибок нет.
    pub fn counted(rx: UnboundedReceiver<Box<RawValue>>, unread: Unread) -> LogRx {
        LogRx { rx, unread: Some(unread), held: 0 }
    }

    /// Подтвердить отданное читателю (он вернулся за следующим). Ошибок нет.
    fn ack(&mut self) {
        if let Some(u) = &self.unread
            && self.held > 0
        {
            u.fetch_sub(self.held, Ordering::Release);
        }
        self.held = 0;
    }

    /// Следующее уведомление (как UnboundedReceiver::recv; отмена безопасна). None — подписка закрыта.
    pub async fn recv(&mut self) -> Option<Box<RawValue>> {
        self.ack();
        let m = self.rx.recv().await;
        if m.is_some() && self.unread.is_some() {
            self.held = 1;
        }
        m
    }

    /// Уведомление без ожидания (как UnboundedReceiver::try_recv). Ошибки: пусто / закрыта.
    pub fn try_recv(&mut self) -> Result<Box<RawValue>, TryRecvError> {
        self.ack();
        let m = self.rx.try_recv();
        if m.is_ok() && self.unread.is_some() {
            self.held = 1;
        }
        m
    }

    /// Уведомлений в очереди приёмника. Ошибок нет.
    pub fn len(&self) -> usize {
        self.rx.len()
    }

    /// Очередь пуста. Ошибок нет.
    pub fn is_empty(&self) -> bool {
        self.rx.is_empty()
    }
}

impl Drop for LogRx {
    /// Снятый приёмник списывает отданное и непрочитанное: сначала закрывается (новые отправки не проходят — их
    /// списывает send), затем вычитывает очередь.
    fn drop(&mut self) {
        if self.unread.is_none() {
            return;
        }
        self.rx.close();
        let mut n = self.held;
        while self.rx.try_recv().is_ok() {
            n += 1;
        }
        self.held = n;
        self.ack();
    }
}

/// Отправить логи `idx` блока `logs` в канал подписки со счётом ленты `unread` (прибавка ДО отправки — читатель не
/// спишет раньше). Возвращает: false — приёмник снят (неотправленное списано). Ошибок нет.
pub fn send(tx: &UnboundedSender<Box<RawValue>>, idx: &[usize], logs: &[Value], unread: &AtomicUsize) -> bool {
    unread.fetch_add(idx.len(), Ordering::AcqRel);
    for (k, i) in idx.iter().enumerate() {
        let Ok(raw) = serde_json::value::to_raw_value(&logs[*i]) else {
            unread.fetch_sub(1, Ordering::Release);
            continue;
        };
        if tx.send(raw).is_err() {
            unread.fetch_sub(idx.len() - k, Ordering::Release);
            return false;
        }
    }
    true
}

/// Новый канал подписки ленты квитанций. Ошибок нет.
pub fn channel(unread: &Unread) -> (UnboundedSender<Box<RawValue>>, LogRx) {
    let (tx, rx) = mpsc::unbounded_channel();
    (tx, LogRx::counted(rx, unread.clone()))
}
