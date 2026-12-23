//! Папка: core/manual_own — ручные действия владельца (решения 587–588): «Продано вручную» с возвратом ввода человека,
//! кнопки ждущей частичной сделки. Состав — README.md папки.
//! Кто вызывает: core (manual_halted.rs, manual_return.rs, manual.rs, cash_return_*.rs, ledger.rs, partial.rs, commands.rs).
//! От чего зависит: core. Настройки: в шапках файлов.

pub mod claim;
pub mod human_hold;
pub mod human_sale;
pub mod load;
pub mod sold_back;
pub mod sold_check;
pub mod sold_text;
