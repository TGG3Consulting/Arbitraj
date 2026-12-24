//! Файл: venues/bsc_dex/directory/banned_now.rs
//! Что делает: решение 409 (t194, п. г) — снимок исключённых пулов (проверка «кто меняет», Snap.banned) для горячего
//! пути котировки: quote/select.rs спрашивает Directory::banned на каждый пул, и раньше это было чтение под RwLock
//! всего справочника с копией строки причины. Здесь — карта «физический пул → причина» за ArcSwap (чтение без замка),
//! причина Arc<str> (без копии строки). Пишет только Directory::ban под замком справочника, вслед за Snap.banned,
//! поэтому порядок записей и содержимое те же.
//! Кто вызывает: directory/mod.rs (ban, unban, banned), quote/size_memory/stamp.rs (changes).
//! От чего зависит: core/types (PoolRef), arc-swap.
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use arc_swap::ArcSwap;

use crate::core::types::PoolRef;

/// Исключённые пулы: физический пул (`PoolRef::site`) → причина.
pub struct BannedNow(ArcSwap<HashMap<PoolRef, Arc<str>>>, AtomicU64);

impl Default for BannedNow {
    /// Что делает: пустой снимок. Ошибок нет.
    fn default() -> Self {
        Self(ArcSwap::from_pointee(HashMap::new()), AtomicU64::new(0))
    }
}

impl BannedNow {
    /// Что делает: причина исключения физического пула. Принимает: `PoolRef::site()` пула. Возвращает: причину или
    /// None. Ошибок нет.
    pub fn get(&self, site: &PoolRef) -> Option<Arc<str>> {
        self.0.load().get(site).cloned()
    }

    /// Что делает: новый снимок с записью (вызывать под замком справочника — писатель один). Принимает: физический
    /// пул, причину. Ошибок нет.
    pub fn put(&self, site: PoolRef, why: &str) {
        let mut next = (*self.0.load_full()).clone();
        let was = next.insert(site, Arc::from(why));
        self.0.store(Arc::new(next));
        if was.as_deref() != Some(why) {
            self.1.fetch_add(1, Ordering::AcqRel);
        }
    }

    /// Решение 642: сколько раз состав запретов менялся — растёт после записи; поставлен и снят — две смены. Ошибок нет.
    pub fn changes(&self) -> u64 {
        self.1.load(Ordering::Acquire)
    }

    /// Что делает: новый снимок без записи (снятие запрета, аудит settle-node п. 9; вызывать под замком справочника).
    /// Принимает: физический пул. Ошибок нет.
    pub fn remove(&self, site: &PoolRef) {
        let mut next = (*self.0.load_full()).clone();
        if next.remove(site).is_some() {
            self.0.store(Arc::new(next));
            self.1.fetch_add(1, Ordering::AcqRel);
        }
    }
}
