//! Файл: venues/bsc_dex/pools/universe_risen.rs
//! Что делает: решение 669 — подключённые пулы, которые слушаются только по добавлению ликвидности, а деньги у них с прошлого
//! круга изменились (universe_thin.rs). Пачка, у которой есть такой пул, перечитывает его с узла и, если он стал глубоким,
//! возвращает в полную подписку (depth_review.rs — тот же путь, что при смене курса). Сигнал вселенной — не чаще раза в минуту.
//! Решение 694: у рынка свой такой набор (книга глубины у каждого реестра своя) — пишет его перепроверка спящих (asleep_lap.rs),
//! сигнал — после каждой порции; приём пачки снимает её пулы из набора (session.rs): они только что прочитаны.
//! Кто вызывает: pools/{universe_asleep, universe_thin, asleep_lap, depth_review, session, rate_cell}.rs. От чего зависит: tokio (watch). Настройки: нет.

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::watch;

use crate::core::types::PoolRef;

/// Пулы к перечитыванию (см. шапку). Дешёво клонируется.
#[derive(Clone)]
pub struct Risen(Arc<Inner>);

struct Inner {
    set: Mutex<HashSet<PoolRef>>,
    /// Не прочитались: их черёд — в следующем круге.
    later: Mutex<HashSet<PoolRef>>,
    /// Со времени прошлого сигнала кого-то добавили.
    fresh: AtomicBool,
    up: watch::Sender<u64>,
    woken: AtomicUsize,
}

impl Default for Risen {
    fn default() -> Risen {
        Risen(Arc::new(Inner {
            set: Default::default(),
            later: Default::default(),
            fresh: Default::default(),
            up: watch::channel(0).0,
            woken: Default::default(),
        }))
    }
}

impl Risen {
    fn lock(&self) -> MutexGuard<'_, HashSet<PoolRef>> {
        self.0.set.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Пулы — к перечитыванию; пачки узнают по announce. Ошибок нет.
    pub fn add(&self, list: impl IntoIterator<Item = PoolRef>) {
        let mut set = self.lock();
        let was = set.len();
        set.extend(list);
        self.0.fresh.fetch_or(set.len() > was, Ordering::Relaxed);
    }

    /// Пулы не прочитались: повторять каждую минуту незачем — узел или пул отвечает ошибкой, — снова со следующего круга. Ошибок нет.
    pub fn put_off(&self, list: impl IntoIterator<Item = PoolRef>) {
        self.0.later.lock().unwrap_or_else(|p| p.into_inner()).extend(list);
    }

    /// Добавили, кого перечитать, — сигнал пачкам. Ошибок нет.
    pub fn announce(&self) {
        if self.0.fresh.swap(false, Ordering::Relaxed) {
            self.0.up.send_modify(|n| *n += 1);
        }
    }

    /// Подписка на announce. Ошибок нет.
    pub fn watch(&self) -> watch::Receiver<u64> {
        self.0.up.subscribe()
    }

    /// Забрать свои пулы. Принимает: пулы пачки по порядку. Возвращает: их номера. Ошибок нет.
    pub fn take<'a>(&self, mine: impl Iterator<Item = &'a PoolRef>) -> Vec<usize> {
        let mut set = self.lock();
        if set.is_empty() {
            return Vec::new();
        }
        mine.enumerate().filter(|(_, r)| set.remove(*r)).map(|x| x.0).collect()
    }

    /// Новый круг: отложенные — снова в очереди, а проснувшиеся и ушедшие не нужны. Ошибок нет.
    pub fn turn(&self, asleep: &HashSet<PoolRef>) {
        let later = std::mem::take(&mut *self.0.later.lock().unwrap_or_else(|p| p.into_inner()));
        self.add(later);
        self.lock().retain(|r| asleep.contains(r));
    }

    /// Ещё `n` пулов снова слушаются полностью. Ошибок нет.
    pub fn woke(&self, n: usize) {
        self.0.woken.fetch_add(n, Ordering::Relaxed);
    }

    /// Сколько пулов разбужено с запуска. Ошибок нет.
    pub fn woken(&self) -> usize {
        self.0.woken.load(Ordering::Relaxed)
    }
}
