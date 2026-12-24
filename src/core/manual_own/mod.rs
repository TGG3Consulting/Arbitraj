//! Папка: core/manual_own — ручные действия владельца (решения 587–588): «Продано вручную» с возвратом ввода человека,
//! кнопки ждущей частичной сделки. Состав — README.md папки.
//! Кто вызывает: core (manual_halted.rs, manual_return.rs, manual.rs, cash_return_*.rs, ledger.rs, partial.rs, commands.rs).
//! От чего зависит: core. Настройки: в шапках файлов.

pub mod claim;
pub mod hold;
pub mod human_hold;
pub mod human_sale;
pub mod late_ask;
pub mod late_sale;
pub mod left;
pub mod load;
pub mod partial_cmd;
pub mod partial_row;
pub mod partial_wait;
pub mod sold;
pub mod sold_back;
pub mod sold_check;
pub mod sold_text;
pub mod stop_book;
pub mod stop_end;
pub mod stop_late;
pub mod stop_lost;
pub mod stop_pause;
pub mod stop_row;
pub mod stop_wait;
pub mod taken_value;
