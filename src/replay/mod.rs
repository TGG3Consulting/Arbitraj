//! Файл: replay/mod.rs
//! Что делает: этапы 5–7 полного цикла на УЖЕ ЗАПИСАННЫХ данных (решение владельца 04.12.2026, вариант А):
//! Также: сырой журнал бирж — фильтр монет и появление сигнала биржа ↔ биржа (raw_*; docs/notes/raw-replay.md).
//! лента и момент решения (этап 5: moments.rs, feed_window.rs), офлайн-источник полного расчёта (этап 6: source.rs,
//! dex_side.rs, ctx.rs, settings_at.rs, calcs.rs) и сравнение двух прогонов (этап 7: run.rs, row.rs, compare.rs).
//! Код бота не меняется: модель затрат — costs::evaluate_with (costs.rs), поиск объёма — size_search::search, стаканы —
//! gateway/frozen.rs FrozenBook и core/window_at.rs books_before, затраты плана — core/plan_costs.rs.
//! Масштаб прогона (части тяжёлых окон, контрольные точки, ресурсы): sched.rs, win_*.rs, ckpt.rs, gov.rs, assemble.rs.
//! Инструкция и границы «точно / приблизительно / нет входа» — docs/notes/cycle-replay.md.
//! Кто вызывает: src/bin/cycle_replay.rs, src/bin/raw_replay.rs, тесты (tests/cycle_replay.rs, tests/raw_replay.rs).
//! От чего зависит: core (costs, size_*, plan_costs, uncapped_replay_plan, window_at, episode, window), settings,
//! storage (db, episode_files, journal), rusqlite (базы — только чтение).
//! Настройки: модели — из истории настроек на момент (settings_at.rs).

pub mod assemble;
pub mod book_shadow;
pub mod book_state;
pub mod book_unsorted;
pub mod book_walk;
pub mod calcs;
pub mod ckpt;
pub mod compare;
pub mod ctx;
pub mod db;
pub mod dex_side;
pub mod eval;
pub mod feed_window;
pub mod gov;
pub mod moments;
pub mod progress;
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
pub mod row;
pub mod run;
pub mod sched;
pub mod sched_src;
pub mod settings_at;
pub mod sides;
pub mod source;
pub mod tap_fast;
pub mod walk_save;
pub mod win_ck;
pub(crate) mod win_feed;
pub mod win_job;
pub mod win_scan;
pub mod win_src;
pub mod win_walk;
