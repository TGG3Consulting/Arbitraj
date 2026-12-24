//! Файл: venues/bsc_dex/pools/universe_first_pick.rs
//! Что делает: решение 635 — когда вселенной пересчитать отбор кругов для проверок (universe_select.rs run) после отбора:
//! - отобрано хоть что-то — обычный период dex.quoter_check_s, как раньше;
//! - отбор пуст (служба только что пошла, граф ещё не наполнен) — не ждать весь период: снова, как только пулов стало
//!   хотя бы вдвое больше, чем было при пустом отборе (число лишних отборов растёт как логарифм числа пулов, а не с каждым
//!   пулом), или подключено найденное первым проходом волн; не наступило ни то, ни другое — обычный период;
//! - пулов нет вовсе — отбора нет: ждём событие вселенной (universe_select.rs).
//!
//! Было: первый отбор шёл на пустом графе, следующий — через dex.quoter_check_s (15 минут при 900): налоги и сверка не
//! начинались, кругов не было.
//! Кто вызывает: pools/universe_select.rs (run).
//! От чего зависит: parts_universe.rs (Universe), pools/{registry, universe_queue}.rs.
//! Настройки: нет своих (период передаёт вызывающий — dex.quoter_check_s).

use std::time::Duration;

use tokio::sync::Notify;
use tokio::time::Instant;

use super::super::parts_universe::Universe;

/// Пулов, на которых идёт отбор: свои вселенной и рыночные (peer). Ошибок нет.
pub fn size(u: &Universe) -> usize {
    let peer = u.reg.peer().map_or(0, |m| m.snapshot().len());
    u.reg.snapshot().len() + peer
}

/// Ждёт следующего отбора (см. шапку). Принимает: вселенную, событие вселенной (universe_kick.rs), пуст ли прошлый отбор,
/// сколько было пулов, период. Возвращает: true — отбирать сразу; false — период прошёл, ждать события. Ошибок нет.
pub async fn next(u: &Universe, wake: &Notify, empty: bool, was: usize, pause: Duration) -> bool {
    if !empty {
        tokio::time::sleep(pause).await;
        return false;
    }
    let end = Instant::now() + pause;
    let mut woken = false;
    loop {
        tokio::select! {
            // Событие, взятое здесь, не теряется: по концу периода отбор идёт сразу.
            _ = tokio::time::sleep_until(end) => return woken,
            _ = u.unrated.first_pass() => return true,
            _ = wake.notified() => {
                woken = true;
                if size(u) >= was.saturating_mul(2).max(1) {
                    return true;
                }
            }
        }
    }
}
