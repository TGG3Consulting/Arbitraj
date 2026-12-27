//! Файл: venues/bsc_dex/exec/module/mod.rs — решение 610: размещение модулей рынка (Nabla, BrownFi, Clober V1, Lighter V1,
//! Mangrove, o1) кошельком бота: code.rs — сборка из репозитория и её сверка; args.rs — аргументы конструктора из настроек
//! DEX, сверенные со справочником сети; deploy.rs — оценка, отправка, сверка кода, запись в настройки; busy.rs — одно
//! размещение на DEX; reserve.rs — запас ETH модуля EtherVista (решение 704); unknown.rs — адрес контракта и что делать, когда итог развёртывания не установлен (и у исполнителя, заёмщика).

pub mod args;
mod busy;
pub mod code;
pub mod deploy;
pub mod reserve;
pub mod unknown;
#[cfg(test)]
mod tests;
