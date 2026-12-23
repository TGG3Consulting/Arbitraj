//! Файл: venues/bsc_dex/allow/mod.rs
//! Что делает: решение 586 — экран «Разрешения» кошелька площадки DEX: получатели-кандидаты (spenders.rs), список с
//! остатком на голове (read.rs), отзыв неиспользуемого по подтверждению владельца (revoke.rs). Объявление —
//! gateway/allowances.rs, реализация для адаптера — venue_allow.rs.
pub mod read;
pub mod revoke;
pub mod spenders;
#[cfg(test)]
mod tests;
