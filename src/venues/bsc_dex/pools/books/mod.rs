//! Файл: venues/bsc_dex/pools/books/mod.rs
//! Что делает: решение 585 ч. 4 (группа 1) — книги заявок ончейн Clober V1, Lighter V1, Mangrove (PoolState::Levels):
//! чтение и проверка рынка (load, clober_walk, lighter_v1, mangrove), квотер (quote), события (events), вселенная
//! DEX ↔ DEX (universe), общее чтение пачкой (read), чтение перед ордером одним шагом (before_order).
//! Кто вызывает: pools/*, quote/market_selection.rs, check/{emitter, probe_calls}.rs, pools/module_kinds/*.
//! От чего зависит: core/types/book_levels.rs, quote/levels_*.rs. Настройки — в шапках файлов.
pub mod before_order;
mod clober_v1;
mod clober_walk;
pub mod events;
pub mod load;
mod lighter_v1;
mod mangrove;
pub mod quote;
mod read;
pub mod universe;
