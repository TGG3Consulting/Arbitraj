//! Файл: venues/bsc_dex/allow/mod.rs
//! Что делает: решение 586 — экран «Разрешения» кошелька площадки DEX: получатели (spenders.rs), прежние исполнители и
//! адреса истории (past.rs), пары чтения (pairs.rs), список с остатком на голове (read.rs), запрет под незавершённую
//! сделку (hold.rs), отзыв неиспользуемого по подтверждению владельца (revoke.rs). Объявление —
//! gateway/allowances.rs, реализация для адаптера — venue_allow.rs.
pub mod hold;
pub mod pairs;
pub mod past;
pub mod read;
pub mod revoke;
pub mod spenders;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_past;
