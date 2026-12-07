//! Файл: venues/bsc_dex/pools/izi_idle.rs
//! Что делает: решение 500 (Р21 п. 2, QUEUE-answers.md В2) — пул iZiSwap / Biswap V3 с USDT в паре, у которого на
//! прошлом чтении лесенка пуста, каждым блоком не перечитывается: пустому нечего устаревать, ликвидность в него приходит
//! только событием пула (Mint, AddLimitOrder, у Biswap V3 ещё ChangeFeeVote — pools/abi_izi.rs; событие перечитывает
//! пул на блоке события — events_izi.rs Refresh, listen_log.rs). Пусты обе стороны — пропуск у любого пула (события
//! ликвидности слушаются и в «только ликвидность»). Пуста одна — пропуск только у пула в полной подписке (обмены
//! приходят: обмен в другую сторону может наполнить пустую). Пул не инициализирован (sqrtPrice = 0), не прочитан или
//! недостоверен — перечитывается как раньше. Пары не с USDT (ladder_counter.rs) — не здесь, как раньше.
//! Кто вызывает: pools/per_block.rs (others, отбор пулов блока).
//! От чего зависит: pools/registry.rs (Entry), core/types (PoolState).
//! Настройки: нет (базовое поведение).

use crate::core::types::PoolState;

use super::registry::Entry;

/// Пропустить ли перечитывание пула на этом блоке. Принимает: состояние пула, признак «только ликвидность» (asleep),
/// достоверность записи. Возвращает: true — лесенка пуста по правилу шапки. Ошибок нет.
pub fn idle(state: &PoolState, asleep: bool, valid: bool) -> bool {
    let PoolState::OraclePmm(d) = state else {
        return false;
    };
    if !valid || d.price.is_zero() {
        return false;
    }
    let (q, b) = (d.ladder_quote_in.is_empty(), d.ladder_base_in.is_empty());
    (q && b) || ((q || b) && !asleep)
}

/// То же по записи реестра. Принимает: запись. Ошибок нет.
pub fn idle_entry(e: &Entry) -> bool {
    idle(&e.pool.state, e.asleep, e.valid)
}

#[cfg(test)]
#[path = "izi_idle_tests.rs"]
mod tests;
