//! Файл: venues/bsc_dex/pools/universe_wake_defer.rs
//! Что делает: решение 563 (этап 2в DEX ↔ DEX; суд по перепроверке 2в, П1) — отложенные пробуждения спящих пулов
//! вселенной: канал пробуждения полон — ключи спящих (UniPool::sleep_key: адрес пула или PoolId) не сбрасываются, а
//! ложатся сюда (без повторов, по порядку прихода); universe_wake.rs разбирает их, когда в канале появляется место
//! (спящие перечитываются из uni_sleep — пул, проснувшийся иначе, уже снят). Предел — число ключей (памяти); сверх
//! предела ключ не берётся и считается (UniStatus.wake_dropped): такой пул оценит следующее событие добавления
//! ликвидности.
//! П2 (суд по перепроверке 2в): список живёт в Universe (Later), а не в задаче пробуждения, — пересборка сеанса
//! слушателей, смена dex.* или источника и перезапуск службы его не теряют; ключи снимаются со списка только ПОСЛЕ
//! отправки пулов в канал (peek → take): прерванный разбор ничего не теряет.
//! Кто вызывает: pools/universe_wake.rs; parts_universe.rs (Universe.wake_later).
//! От чего зависит: std.
//! Настройки: нет (предел — universe_live.rs PENDING_MAX, тот же предел памяти, что у не оценённых пулов).

use std::collections::{HashSet, VecDeque};
use std::sync::{Arc, Mutex};

/// Отложенные ключи вселенной (общие для сеансов пробуждения). Дешёво клонируется.
pub type Later = Arc<Mutex<Deferred>>;

/// Отложенные ключи (см. шапку). По умолчанию предел 0 — задаёт set_cap (universe_wake.rs).
#[derive(Default)]
pub struct Deferred {
    order: VecDeque<String>,
    seen: HashSet<String>,
    cap: usize,
}

impl Deferred {
    /// Пустой список с пределом `cap` ключей. Ошибок нет.
    pub fn new(cap: usize) -> Deferred {
        Deferred { order: VecDeque::new(), seen: HashSet::new(), cap }
    }

    /// Предел числа ключей (уже взятые сверх нового предела не снимаются). Ошибок нет.
    pub fn set_cap(&mut self, cap: usize) {
        self.cap = cap;
    }

    /// Первые до `n` ключей без снятия (снимает take после отправки). Ошибок нет.
    pub fn peek(&self, n: usize) -> Vec<String> {
        self.order.iter().take(n.max(1)).cloned().collect()
    }

    /// Пусто ли. Ошибок нет.
    pub fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    /// Сколько ключей ждёт. Ошибок нет.
    pub fn len(&self) -> usize {
        self.order.len()
    }

    /// Кладёт ключи (повтор — не кладётся). Возвращает: сколько новых ключей не взято (предел). Ошибок нет.
    pub fn push(&mut self, keys: impl IntoIterator<Item = String>) -> usize {
        let mut lost = 0;
        for k in keys {
            if self.seen.contains(&k) {
                continue;
            }
            if self.order.len() >= self.cap {
                lost += 1;
                continue;
            }
            self.seen.insert(k.clone());
            self.order.push_back(k);
        }
        lost
    }

    /// Забирает до `n` ключей по порядку прихода. Ошибок нет.
    pub fn take(&mut self, n: usize) -> Vec<String> {
        let k = n.max(1).min(self.order.len());
        let out: Vec<String> = self.order.drain(..k).collect();
        for x in &out {
            self.seen.remove(x);
        }
        out
    }
}
