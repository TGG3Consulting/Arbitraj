//! Файл: venues/bsc_dex/node/receipts_count.rs
//! Что делает: решение 570 (этап 2б DEX ↔ DEX; суд С-2б-4, П2) — счёт подтверждений рыночной ленты квитанций только
//! при последователе вселенной: без него лента и её читатели ничего не считают (как до этапа 2б).
//! Включение / выключение под замком ленты (Feed::deliver раздаёт под тем же замком — блок целиком либо со счётом,
//! либо без): State.counting и признак Follow.on, затем каждая подписка получает новый канал (со счётом или без), а
//! прежний отправитель снимается — читатель дочитывает старый канал и переходит на новый (log_rx.rs advance). Логи
//! старого канала считаются по его правилу, нового — по его: счётчик не уходит ниже нуля и не залипает.
//!
//! Кто вызывает: node/receipts_follow.rs (follower — включить; run — выключить, когда последователь не нужен).
//! От чего зависит: receipts.rs (Feed, State), log_rx.rs (LogRx::channel).
//! Настройки: нет.

use std::sync::atomic::Ordering;

use super::log_rx::LogRx;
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
