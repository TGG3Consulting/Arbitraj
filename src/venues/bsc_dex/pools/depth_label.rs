//! Файл: venues/bsc_dex/pools/depth_label.rs
//! Что делает: адрес пула текстом — для записей журнала, экранов и порядка пулов пары (вынесено из depth_book.rs решением 640-б; прежний
//! путь depth_book::label сохранён) — и оценка памяти книги глубины для журнала вселенной.
//! Кто вызывает: pools/depth_book.rs (pub use), pools/universe_load.rs (memory). От чего зависит: core/types, pools/depth_book.rs.
//! Настройки: нет.

use crate::core::types::PoolRef;

use super::depth_book::{Book, Slot};

/// Адрес пула или PoolId (V4) — для текстов. Ошибок нет.
pub fn label(r: &PoolRef) -> String {
    match r {
        PoolRef::Contract(a) => a.to_string(),
        PoolRef::Singleton { id, .. } => id.to_string(),
        PoolRef::Member { contract, coin } => format!("{contract}/{coin}"),
        // Решение 295: пара многомонетного пула — контракт и пара.
        PoolRef::Multi {
            contract,
            token0,
            token1,
        } => format!("{contract}/{token0}/{token1}"),
    }
}

impl Book {
    /// Решение 640-б: слотов в книге и сколько из них с памятью выходов пулов курса, и память — байт, оценка по размеру слота, подписи и
    /// таблицы хеша (без учёта распределителя). Ошибок нет.
    pub fn memory(&self) -> (usize, usize, usize) {
        let m = self.m.read().unwrap_or_else(|p| p.into_inner());
        let slot = size_of::<Slot>() + size_of::<PoolRef>() + 1;
        let memo = m.values().filter(|s| s.rate_memo.is_some()).count();
        let text: usize = m.values().map(|s| s.label.capacity()).sum();
        (m.len(), memo, m.capacity() * slot + text)
    }
}
