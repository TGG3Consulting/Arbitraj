//! Индексы в памяти ордеров, которые исполняет другой участник: PancakeSwap X (pancakex_orders.rs) и Tristero
//! (tristero_orders.rs). Восстанавливаются один раз при открытии учёта; дальше обычная сделка без таких ордеров к базе
//! не обращается.
//! Кто вызывает: storage/ledger_db.rs (поле orders). От чего зависит: rusqlite. Настройки: нет.
use super::{pancakex_orders, tristero_orders};
use rusqlite::Connection;

pub(crate) struct Index {
    pub(crate) pancakex: pancakex_orders::Index,
    pub(crate) tristero: tristero_orders::Index,
}

impl Index {
    /// Что делает: читает незакрытые ордера из учёта. Ошибки: SQLite.
    pub(crate) fn restore(c: &Connection) -> rusqlite::Result<Self> {
        Ok(Self {
            pancakex: pancakex_orders::Index::restore(c)?,
            tristero: tristero_orders::Index::restore(c)?,
        })
    }

    /// Что делает: индексы не прочитаны — новые подписи запрещены, прочая торговля идёт. Ошибок нет.
    pub(crate) fn unavailable() -> Self {
        Self {
            pancakex: pancakex_orders::Index::unavailable(),
            tristero: tristero_orders::Index::unavailable(),
        }
    }
}
