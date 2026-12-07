//! Файл: venues/bsc_dex/pools/stale_singleton.rs
//! Что делает: прочитанная запись общего контракта (Ambient, Fluid DEX Lite — состояние с отметкой головы,
//! singleton_stamp) устарела к записи: отметка не текущей головы, а пул уже в реестре. Реестр такую запись не
//! принимает (registry.rs put_observed — прежняя запись остаётся); раньше чтение при этом считалось «прочитан» молча.
//! Здесь — причина для журнала и для итога чтения (StaleData: пул не выходит из «загружается», повтор — обычным путём).
//! Кто вызывает: reload.rs (put_emit), reload_many.rs (group).
//! От чего зависит: registry.rs (Entry, contains), listen.rs (Pools).
//! Настроек нет.

use crate::gateway::errors::{ErrorCode, GatewayError};
use crate::storage::journal::Level;

use super::listen::Pools;
use super::registry::Entry;

/// Причина отказа записи: отметка головы не текущая и пул уже в реестре. Принимает: окружение пачки, запись.
/// Возвращает: текст или None (запись будет принята). Ошибок нет.
pub fn why(p: &Pools, e: &Entry) -> Option<String> {
    let s = e.pool.state.singleton_stamp()?;
    if s.current() || !p.reg.contains(&e.pool.reference) {
        return None;
    }
    Some(format!(
        "{} {}: чтение общего контракта на блоке {} устарело к записи (голова сменилась) — запись не принята, \
         в реестре прежнее состояние, повтор чтения",
        e.family.title, e.ticker, e.synced_block
    ))
}

/// Запись в журнал и ошибка StaleData для итога чтения. Принимает: окружение пачки, причину. Возвращает: ошибку.
pub async fn note(p: &Pools, why: String) -> GatewayError {
    p.ctx.log(Level::Warn, "dex.pool", why.clone(), None).await;
    p.ctx.err(ErrorCode::StaleData, why)
}
