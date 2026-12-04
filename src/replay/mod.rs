//! Файл: replay/mod.rs
//! Что делает: прогоны «до/после» по записанным данным бота без живой сети. Сейчас — сырой журнал бирж: фильтр монет
//! и появление сигнала направлений биржа ↔ биржа (решение владельца 04.12.2026; docs/notes/raw-replay.md).
//! Кто вызывает: bin/raw_replay.rs, tests/raw_replay.rs.
//! От чего зависит: core, gateway, venues (функции разбора адаптеров), settings, storage.
//! Настройки: нет своих.

pub mod raw_bingx;
pub mod raw_cmp;
pub mod raw_eval;
pub mod raw_filter;
pub mod raw_mexc;
pub mod raw_out;
pub mod raw_read;
pub mod raw_run;
pub mod raw_settings;
pub mod raw_signal;
pub mod raw_state;
pub mod raw_venue;
