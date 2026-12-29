//! Файл: api/mod.rs
//! Что делает: веб-сервер для интерфейса (axum): REST и WebSocket.
//! Кто вызывает: main.rs.
//! От чего зависит: settings, storage, gateway, notify, secrets. Никогда — venues.
//! Настройки: нет своих; адрес — аргумент запуска --listen.

pub mod balances;
pub mod allowances;
pub mod modules;
pub mod borrower;
pub mod cash_transfer;
pub mod check;
pub mod coins;
pub mod coins_units;
pub mod control;
pub mod core_api;
pub mod gas_buy;
pub mod manual_gas;
pub mod sell_band;
pub mod notify_queue;
pub mod delist;
pub mod detached;
pub mod deposit_hold;
pub mod dex;
pub mod dex_dry;
pub mod dex_executor;
pub mod dex_graph;
pub mod dex_universe;
pub mod dex_key;
pub mod dex_sources;
pub mod episodes;
pub mod first_run;
mod first_run_dex;
pub mod guard;
pub mod journal;
pub mod pool_cond_stat;
pub mod proceeds;
pub mod raw_log;
pub mod report;
pub mod route_funds;
pub mod rules;
pub mod rules_codes;
pub mod rules_meta;
pub mod secrets;
pub mod server;
pub mod settings;
pub mod settings_io;
pub mod settings_io_apply;
pub mod settings_io_fmt;
pub mod settings_io_quotes;
pub mod settings_io_venues;
pub mod signal_log;
pub mod state;
pub mod static_ui;
pub mod tip_share;
pub mod uncapped;
pub mod venues;
pub mod wallet_queue;
pub mod wallets;
pub mod wallet_address;
pub mod wallets_chain;
pub mod wallets_dex;
pub mod wallets_list;
pub mod wallets_migrate;
pub mod wallets_net;
mod wallets_sources;
pub mod wallets_view;
pub mod windows;
pub mod ws;
