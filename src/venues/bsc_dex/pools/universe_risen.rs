//! Файл: venues/bsc_dex/pools/universe_risen.rs
//! Что делает: решение 669 — подключённые пулы, которые слушаются только по добавлению ликвидности, а деньги у них с прошлого
//! круга изменились (universe_thin.rs). Пачка, у которой есть такой пул, перечитывает его с узла и, если он стал глубоким,
//! возвращает в полную подписку (depth_review.rs — тот же путь, что при смене курса). Сигнал — не чаще раза в минуту.
//! Пишет только круг перепроверки вселенной; у рынка сигнала не бывает.
//! Кто вызывает: pools/{universe_asleep, universe_thin, depth_review, rate_cell}.rs. От чего зависит: tokio (watch). Настройки: нет.

use std::collections::HashSet;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::watch;

use crate::core::types::PoolRef;

/// Пулы к перечитыванию (см. шапку). Дешёво клонируется.
#[derive(Clone)]
pub struct Risen(Arc<Inner>);

struct Inner {
    set: Mutex<HashSet<PoolRef>>,
    up: watch::Sender<u64>,
    woken: AtomicUsize,
}

impl Default for Risen {
    fn default() -> Risen {
        Risen(Arc::new(Inner { set: Default::default(), up: watch::channel(0).0, woken: Default::default() }))
    }
}

impl Risen {
    fn lock(&self) -> MutexGuard<'_, HashSet<PoolRef>> {
        self.0.set.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Пулы — к перечитыванию; пачки узнают по announce. Ошибок нет.
    pub fn add(&self, list: impl IntoIterator<Item = PoolRef>) {
        self.lock().extend(list);
    }

    /// Есть кого перечитать — сигнал пачкам. Ошибок нет.
    pub fn announce(&self) {
        if !self.lock().is_empty() {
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

    /// Оставить только спящих: проснувшиеся и ушедшие не нужны. Ошибок нет.
    pub fn keep(&self, asleep: &HashSet<PoolRef>) {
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
