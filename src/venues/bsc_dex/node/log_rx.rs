//! Файл: venues/bsc_dex/node/log_rx.rs
//! Что делает: приёмник уведомлений подписки (Sub.rx — ws.rs, receipts_handle.rs) и счёт подтверждений рыночной ленты
//! квитанций для последователя вселенной (решение 570, этап 2б DEX ↔ DEX; суд С-2б-3 п. 1, С-2б-4):
//! - подписка WebSocket и подписка ленты БЕЗ последователя — прежний приёмник tokio, ничего не считается;
//! - при последователе (receipts_count.rs) лента переключает каналы подписок: старый канал без счёта закрывается и
//!   дочитывается, следующий (слот Next) — со счётом Acks: лента прибавляет число логов ДО отправки (send), читатель
//!   списывает лог, когда возвращается за следующим (recv / try_recv) — забрал и передал дальше прошлый; снятый
//!   приёмник списывает остаток. Граница «без счёта / со счётом» — граница каналов: логи не путаются;
//! - ноль счётчика — все читатели забрали всё разосланное; тот, кто обнулил, будит ждущий поток последователя
//!   (unpark) — ожидание без опроса (wait_zero).
//!
//! Кто вызывает: ws.rs, receipts_handle.rs (Sub), receipts.rs, receipts_count.rs (send, переключение), receipts_idle.rs,
//! receipts_index.rs (wait_zero), читатели подписок — recv / try_recv (сторож tests/dexdex_follow_readers_guard.rs).
//! От чего зависит: tokio (mpsc), std::thread (park / unpark). Настройки: нет.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::SeqCst};
use std::sync::{Arc, Mutex, TryLockError};
use std::thread::Thread;
use std::time::Instant;

use serde_json::Value;
use serde_json::value::RawValue;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, error::TryRecvError};

/// Счёт подтверждений ленты: логи, отправленные подпискам со счётом и не забранные читателями (+1 на время раздачи
/// рынку — receipts_follow.rs), и ждущий нуля поток.
#[derive(Default)]
pub struct Acks {
    unread: AtomicUsize,
    waiting: AtomicBool,
    waiter: Mutex<Option<Thread>>,
}

/// Общий счёт ленты. Дешёво клонируется.
pub type Unread = Arc<Acks>;

/// Слот следующего канала подписки (переключение счёта): лента кладёт его ДО закрытия текущего.
pub type Next = Arc<Mutex<Option<LogRx>>>;

impl Acks {
    /// Прибавить `n` отправленных. Ошибок нет.
    pub fn add(&self, n: usize) {
        self.unread.fetch_add(n, SeqCst);
    }

    /// Списать `n` забранных; обнулил — разбудить ждущий поток. Замок ждущего — без ожидания (С-2б-6 П7: рабочий поток
    /// рынка не ждёт поток SCHED_IDLE): занят — его держит сам ждущий до перепроверки нуля или другой будящий. Ошибок нет.
    pub fn sub(&self, n: usize) {
        if n > 0 && self.unread.fetch_sub(n, SeqCst) == n && self.waiting.load(SeqCst) {
            let w = match self.waiter.try_lock() {
                Ok(w) => w,
                Err(TryLockError::Poisoned(p)) => p.into_inner(),
                Err(TryLockError::WouldBlock) => return,
            };
            if let Some(t) = w.as_ref() {
                t.unpark();
            }
        }
    }

    /// Ждёт нуля (поток спит до unpark или до срока `until`). Возвращает: false — срок вышел раньше. Ошибок нет.
    pub fn wait_zero(&self, until: Option<Instant>) -> bool {
        loop {
            if self.unread.load(SeqCst) == 0 {
                return true;
            }
            *self.waiter.lock().unwrap_or_else(|p| p.into_inner()) = Some(std::thread::current());
            self.waiting.store(true, SeqCst);
            if self.unread.load(SeqCst) == 0 {
                self.waiting.store(false, SeqCst);
                return true;
            }
            match until.map(|t| t.checked_duration_since(Instant::now())) {
                None => std::thread::park(),
                Some(Some(d)) if !d.is_zero() => std::thread::park_timeout(d),
                Some(_) => {
                    self.waiting.store(false, SeqCst);
                    return false;
                }
            }
            self.waiting.store(false, SeqCst);
        }
    }
}

/// Приёмник подписки (см. шапку).
pub struct LogRx {
    rx: UnboundedReceiver<Box<RawValue>>,
    /// Счёт этого канала; None — без счёта.
    acks: Option<Unread>,
    /// Отдан читателю и не подтверждён (0 или 1).
    held: usize,
    /// Слот следующего канала (лента квитанций); None — WebSocket.
    next: Option<Next>,
}

/// Приёмник WebSocket: без счёта и переключения. Ошибок нет.
impl From<UnboundedReceiver<Box<RawValue>>> for LogRx {
    fn from(rx: UnboundedReceiver<Box<RawValue>>) -> LogRx {
        LogRx { rx, acks: None, held: 0, next: None }
    }
}

impl LogRx {
    /// Канал подписки ленты: отправитель, приёмник и его слот следующего канала; `acks` — счёт (None — без счёта).
    /// Ошибок нет.
    pub fn channel(acks: Option<Unread>) -> (UnboundedSender<Box<RawValue>>, LogRx, Next) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        let next = Next::default();
        (tx, LogRx { rx, acks, held: 0, next: Some(next.clone()) }, next)
    }

    /// Подтвердить отданное читателю (он вернулся за следующим). Ошибок нет.
    fn ack(&mut self) {
        if let Some(a) = &self.acks {
            a.sub(self.held);
        }
        self.held = 0;
    }

    /// Канал закрыт: перейти на следующий из слота. Возвращает: false — следующего нет (подписка закрыта).
    fn advance(&mut self) -> bool {
        let Some(n) = self.next.as_ref().and_then(|s| s.lock().unwrap_or_else(|p| p.into_inner()).take()) else {
            return false;
        };
        *self = n;
        true
    }

    /// Следующее уведомление (как UnboundedReceiver::recv; отмена безопасна). None — подписка закрыта.
    pub async fn recv(&mut self) -> Option<Box<RawValue>> {
        loop {
            self.ack();
            match self.rx.recv().await {
                Some(m) => {
                    self.held = usize::from(self.acks.is_some());
                    return Some(m);
                }
                None if self.advance() => {}
                None => return None,
            }
        }
    }

    /// Уведомление без ожидания (как UnboundedReceiver::try_recv). Ошибки: пусто / закрыта.
    pub fn try_recv(&mut self) -> Result<Box<RawValue>, TryRecvError> {
        loop {
            self.ack();
            match self.rx.try_recv() {
                Ok(m) => {
                    self.held = usize::from(self.acks.is_some());
                    return Ok(m);
                }
                Err(TryRecvError::Disconnected) if self.advance() => {}
                Err(e) => return Err(e),
            }
        }
    }
}

impl Drop for LogRx {
    /// Снятый приёмник со счётом списывает отданное и непрочитанное: закрывается (новые отправки не проходят — их
    /// списывает send), затем вычитывает очередь. Следующий канал в слоте снимается вместе со слотом.
    fn drop(&mut self) {
        let Some(a) = self.acks.take() else {
            return;
        };
        self.rx.close();
        let mut n = self.held;
        while self.rx.try_recv().is_ok() {
            n += 1;
        }
        a.sub(n);
    }
}

/// Отправить логи `idx` блока `logs` в канал подписки; `acks` — счёт (прибавка ДО отправки — читатель не спишет
/// раньше; None — без счёта, как до этапа 2б). Возвращает: false — приёмник снят. Ошибок нет.
pub fn send(tx: &UnboundedSender<Box<RawValue>>, idx: &[usize], logs: &[Value], acks: Option<&Acks>) -> bool {
    if let Some(a) = acks {
        a.add(idx.len());
    }
    for (k, i) in idx.iter().enumerate() {
        let Ok(raw) = serde_json::value::to_raw_value(&logs[*i]) else {
            if let Some(a) = acks {
                a.sub(1);
            }
            continue;
        };
        if tx.send(raw).is_err() {
            if let Some(a) = acks {
                a.sub(idx.len() - k);
            }
            return false;
        }
    }
    true
}
