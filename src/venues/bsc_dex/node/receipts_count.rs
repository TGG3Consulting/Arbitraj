//! Файл: venues/bsc_dex/node/receipts_count.rs
//! Что делает: решение 570 (этап 2б DEX ↔ DEX; суд С-2б-4, П2) — счёт подтверждений рыночной ленты квитанций только
//! при последователе вселенной: без него лента и её читатели ничего не считают (как до этапа 2б).
//! Включение / выключение под замком ленты (Feed::deliver раздаёт под тем же замком — блок целиком либо со счётом,
//! либо без): State.counting и признак Follow.on, затем каждая подписка получает новый канал (со счётом или без), а
//! прежний отправитель снимается — читатель дочитывает старый канал и переходит на новый (log_rx.rs advance). Логи
//! старого канала считаются по его правилу, нового — по его: счётчик не уходит ниже нуля и не залипает.
//!
//! send — отправка логов блока подписке, со счётом или без (вынесено из log_rx.rs, решение 620).
//!
//! Кто вызывает: node/receipts_follow.rs (follower — включить; run — выключить, когда последователь не нужен);
//! receipts.rs, receipts_index.rs (send).
//! От чего зависит: receipts.rs (Feed, State), log_rx.rs (LogRx::channel, Acks).
//! Настройки: нет.

use std::sync::atomic::Ordering;

use serde_json::Value;
use serde_json::value::RawValue;
use tokio::sync::mpsc::UnboundedSender;

use super::log_rx::{Acks, LogRx};
use super::receipts::Feed;

impl Feed {
    /// Счёт подтверждений ленты включить (`on`) или выключить (см. шапку). Тот же режим — ничего. Возвращает:
    /// последний разобранный блок ленты под тем же замком (С-2б-6 П6 — номер последователя). Ошибок нет.
    pub(super) fn set_counting(&self, on: bool) -> Option<u64> {
        let mut s = self.lock();
        let last = *self.inner.last.borrow();
        if s.counting == on {
            return last;
        }
        s.counting = on;
        self.inner.follow.on.store(on, Ordering::SeqCst);
        let acks = self.inner.follow.acks.clone();
        for (_, tx, next) in s.subs.values_mut() {
            let (ntx, rx, nnext) = LogRx::channel(on.then(|| acks.clone()));
            *next.lock().unwrap_or_else(|p| p.into_inner()) = Some(rx);
            *tx = ntx;
            *next = nnext;
        }
        last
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
