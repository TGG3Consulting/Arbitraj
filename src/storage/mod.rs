//! Файл: storage/mod.rs
//! Что делает: хранение — база SQLite, журнал, правила шлюза.
//! Запись сырых сообщений площадок (zstd), файлы и список эпизодов арбитражной ситуации (решение 74), список окон (решение 125;
//! файлы окон — тем же episode_files.rs, своя папка); сообщения дубля «Ручного управления» в Telegram (решение 251 (б),
//! notify_mirror.rs).
//! Кто вызывает: main.rs, settings, api, notify.
//! От чего зависит: rusqlite.
//! Настройки: нет.

pub mod base_mark;
pub mod cex_funds;
pub mod cex_funds_original;
pub mod cex_funds_watch;
pub mod db;
mod db_columns;
pub mod episode_files;
pub mod episodes_db;
pub(crate) mod foreign_orders;
pub mod journal;
mod journal_counted;
pub mod journal_op;
pub mod journal_queue;
mod journal_writer;
pub mod ledger_db;
mod ledger_move;
pub mod notify_mirror;
pub mod raw_clean;
pub(crate) mod pancakex_orders;
pub mod raw_log;
pub mod signal_log;
pub mod rules;
pub mod rules_history;
pub(crate) mod signals_archive;
pub(crate) mod tristero_orders;
pub mod uncapped_db;
pub mod universe_db;
pub mod venue_state;
pub mod wallet_db;
pub mod wallet_mirror;
pub mod wallet_queue;
pub mod windows_db;
pub mod write_modes;
