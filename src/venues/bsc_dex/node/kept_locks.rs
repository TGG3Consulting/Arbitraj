//! Файл: venues/bsc_dex/node/kept_locks.rs
//! Что делает: решение 630 — замки кэша, которые взяло чтение, идущее отдельной задачей (node/kept_read.rs kept), держатся,
//! только пока есть тот, кто это чтение ждёт. Расчёт брошен — замки отпущены сразу, чтение идёт дальше без них: на них
//! стоит и отправка ордера, а ждать брошенное чтение ей нельзя. Такой замок один — сверка сети узла (chain_seen.rs):
//! её делает любой первый запрос к узлу, в том числе внутри чтения.
//! Кто вызывает: node/kept_read.rs (Here, LOCKS), node/chain_seen.rs (alone, lend).
//! От чего зависит: tokio. Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::OwnedMutexGuard;

tokio::task_local! {
    /// Замки чтения, которое идёт этой задачей.
    pub(super) static LOCKS: Arc<Locks>;
}

/// Замки по номеру.
type Held = HashMap<u64, OwnedMutexGuard<()>>;

/// Замки одного чтения (None — ждать его больше некому) и очередь его собственных одновременных запросов.
pub struct Locks(Mutex<Option<Held>>, Arc<tokio::sync::Mutex<()>>);

impl Default for Locks {
    fn default() -> Self {
        Self(Mutex::new(Some(HashMap::new())), Arc::default())
    }
}

impl Locks {
    fn all(&self) -> MutexGuard<'_, Option<Held>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// Страж вызывающего: брошен — все замки чтения отпущены, новых оно не держит.
pub(super) struct Here(pub(super) Arc<Locks>);

impl Drop for Here {
    fn drop(&mut self) {
        let held = self.0.all().take();
        drop(held);
    }
}

/// Замок до конца области: свой или одолженный чтению, пока его ждут.
pub enum Lent {
    Own { _one: OwnedMutexGuard<()> },
    To(Arc<Locks>, u64),
}

impl Drop for Lent {
    fn drop(&mut self) {
        if let Self::To(all, id) = self
            && let Some(m) = all.all().as_mut()
        {
            m.remove(&*id);
        }
    }
}

/// Что делает: внутри чтения отдельной задачей его одновременные запросы делают общее дело (сверку сети) по одному: без
/// замка кэша, отпущенного вместе с вызывающим, каждый послал бы своё. Вне такого чтения — None. Ошибок нет.
pub async fn alone() -> Option<OwnedMutexGuard<()>> {
    let own = LOCKS.try_with(|all| all.1.clone()).ok()?;
    Some(own.lock_owned().await)
}

/// Что делает: держит замок, пока жив итог, а внутри чтения отдельной задачей — ещё и пока его ждут. Принимает: замок.
/// Ошибок нет.
pub fn lend(one: OwnedMutexGuard<()>) -> Lent {
    let Ok(all) = LOCKS.try_with(Arc::clone) else {
        return Lent::Own { _one: one };
    };
    let mut held = all.all();
    let id = held.as_ref().map_or(0, |m| m.keys().max().map_or(0, |k| k + 1));
    if let Some(m) = held.as_mut() {
        m.insert(id, one);
    }
    drop(held);
    Lent::To(all, id)
}
