//! Файл: replay/mod.rs
//! Что делает: этапы 5–7 полного цикла на УЖЕ ЗАПИСАННЫХ данных (решение владельца 04.12.2026, вариант А):
//! лента и момент решения (этап 5: moments.rs, feed_window.rs), офлайн-источник полного расчёта (этап 6: source.rs,
//! dex_side.rs, ctx.rs, settings_at.rs, calcs.rs) и сравнение двух прогонов (этап 7: run.rs, row.rs, compare.rs).
//! Код бота не меняется: модель затрат — costs::evaluate_with (costs.rs), поиск объёма — size_search::search, стаканы —
//! gateway/frozen.rs FrozenBook и core/window_at.rs books_before, затраты плана — core/plan_costs.rs.
//! Инструкция и границы «точно / приблизительно / нет входа» — docs/notes/cycle-replay.md.
//! Кто вызывает: src/bin/cycle_replay.rs, тесты (tests/cycle_replay.rs).
//! От чего зависит: core (costs, size_*, plan_costs, uncapped_replay_plan, window_at, episode, window), settings,
//! storage (db, episode_files, journal), rusqlite (базы — только чтение).
//! Настройки: модели — из истории настроек на момент (settings_at.rs).

pub mod calcs;
pub mod compare;
pub mod ctx;
pub mod db;
pub mod dex_side;
pub mod eval;
pub mod feed_window;
pub mod moments;
pub mod row;
pub mod run;
pub mod settings_at;
pub mod sides;
pub mod source;
