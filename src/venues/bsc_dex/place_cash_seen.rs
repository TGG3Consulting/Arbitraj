//! Файл: venues/bsc_dex/place_cash_seen.rs (модуль place_cash::waiting)
//! Что делает: решение 637 — переводы кошельков, ждущие перечтения кассой DEX ↔ DEX (place_cash.rs): площадка → пары
//! (кошелёк, токен) с Transfer:
//! - seen — перевод пришёл: пара ждёт;
//! - list — кто ждёт (копия, ничего не снимается): шаг кассы, вышедший до чтения, пар не теряет;
//! - Taken — пары пачки на время её чтения: сняты до запроса, поэтому перевод, пришедший во время чтения, ставит пару
//!   снова; пачка прочитана — read (возвращаются только откатившиеся), иначе (ошибка узла, отмена) возвращаются все и
//!   читаются на следующей голове.
//!
//! Размер: пара одна на сколько угодно переводов, токены — только из справочника монет бота (wallet/events.rs known), так
//! что больше «кошельки × монеты справочника» не бывает и при dex_dex.enabled = нет. Пара кошелька, которого сейчас нет в
//! списке или чей ключ закрыт, ждёт без запросов к узлу.
//! Кто вызывает: wallet/events.rs (seen), place_cash.rs (list, Taken). От чего зависит: ничего. Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::sync::{LazyLock, Mutex, MutexGuard};

use alloy_primitives::Address;

/// Пара (кошелёк, токен).
type Pair = (Address, Address);

/// Ждущие пары по площадкам.
type Seen = HashMap<&'static str, HashSet<Pair>>;

static SEEN: LazyLock<Mutex<Seen>> = LazyLock::new(Default::default);

fn lock() -> MutexGuard<'static, Seen> {
    SEEN.lock().unwrap_or_else(|p| p.into_inner())
}

/// Что делает: Transfer токена на кошелёк или с него — пара к перечтению кассой. Принимает: площадку, кошелёк, токен.
/// Ошибок нет.
pub fn seen(venue: &'static str, wallet: Address, token: Address) {
    lock().entry(venue).or_default().insert((wallet, token));
}

/// Что делает: ждущие пары площадки (копия). Ошибок нет.
pub(super) fn list(venue: &'static str) -> HashSet<Pair> {
    lock().get(venue).cloned().unwrap_or_default()
}

/// Ждавшие пары пачки, которая сейчас читается (см. шапку).
pub(super) struct Taken {
    venue: &'static str,
    pairs: Vec<Pair>,
}

impl Taken {
    /// Что делает: снять с ожидания пары пачки `part` перед запросом (не ждавшие — мимо). Ошибок нет.
    pub(super) fn new(venue: &'static str, part: &[Pair]) -> Taken {
        let mut all = lock();
        let pairs = all.get_mut(venue).map(|w| part.iter().copied().filter(|k| w.remove(k)).collect());
        Taken { venue, pairs: pairs.unwrap_or_default() }
    }

    /// Что делает: пачка прочитана — ждут дальше только пары `silent` (откат balanceOf). Ошибок нет.
    pub(super) fn read(mut self, silent: &[Pair]) {
        self.pairs.retain(|k| silent.contains(k));
    }
}

impl Drop for Taken {
    fn drop(&mut self) {
        if !self.pairs.is_empty() {
            lock().entry(self.venue).or_default().extend(self.pairs.drain(..));
        }
    }
}
