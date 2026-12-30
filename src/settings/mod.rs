//! Файл: settings/mod.rs
//! Что делает: хранилище настроек — каталог, проверка, SQLite с историей, изменения на лету.
//! Кто вызывает: main.rs, api, notify, позже ядро и адаптеры.
//! От чего зависит: storage/db.rs.
//! Настройки: все настройки системы (docs/SETTINGS.md). Значений по умолчанию нет.

pub mod accounts;
pub mod catalog;
pub mod coin_alias;
pub mod cycle_cash;
pub mod dex_key;
pub mod circle_view;
pub mod closed_channels;
pub mod evm_profiles;
pub mod hint;
pub mod history;
pub(crate) mod indexer_id;
pub mod live;
pub mod net_currency;
pub mod net_read;
pub mod outbound;
pub mod pinned;
pub mod read;
pub mod read_scope;
pub(crate) mod recommendations;
pub(crate) mod advice;
pub mod schema;
pub mod scope;
pub mod settlement_pin;
pub mod snapshot;
pub mod store;
pub mod store_mark;
pub mod ticker_units;
pub mod tip_matrix;
pub mod value;
pub mod venue_dir;
pub mod venue_for;
pub mod venue_kinds;
pub mod venue_quotes;
pub mod venue_tips;
pub mod wait;
