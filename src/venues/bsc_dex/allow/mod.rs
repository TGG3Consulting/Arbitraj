//! Файл: venues/bsc_dex/allow/mod.rs
//! Что делает: решение 586 — экран «Разрешения» кошелька площадки DEX: получатели (spenders.rs), прежние исполнители
//! и адреса истории (past.rs), внешние источники (sources.rs), кто используется сейчас (used.rs), пары чтения
//! (pairs.rs), список с остатком на голове (read.rs), выпуск и единица монет (supply.rs), запрет под незавершённую
//! сделку (hold.rs), отзыв неиспользуемого по подтверждению владельца (revoke.rs). Объявление — gateway/allowances.rs, реализация для адаптера — venue_allow.rs.
mod doubt;
pub mod hold;
pub mod pairs;
pub mod past;
pub mod read;
pub mod revoke;
pub mod sources;
pub mod spenders;
pub mod supply;
pub mod used;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_past;
#[cfg(test)]
mod tests_places;
#[cfg(test)]
mod tests_sources;
