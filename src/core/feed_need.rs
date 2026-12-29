//! Файл: core/feed_need.rs
//! Что делает: решение 367 (задача t163, доработка по ревью Н2) — какие пары площадки нужны торговле прямо сейчас:
//! их стакан сторож пар подтверждает у биржи заранее и первыми в ведре запросов (feed_confirm_queue.rs). Пара нужна,
//! если по направлению с этой площадкой (покупка или продажа):
//! - строка «Живого экрана» в состоянии «держится» (Holding) или «кандидат» (Candidate) — spreads;
//! - направление стоит в очереди тяжёлого расчёта или считается (queued — снимается после расчёта, candidates.rs).
//!
//! Монеты идущих сделок сторож получает отдельно (feed_hold.rs holders, аргумент deals прохода). Пара — тикер площадки
//! (решение 211, venue_ticker.rs) и валюта стороны направления (решение 770), как в PairHealth.
//! Кто вызывает: core/feed_watch.rs (перед каждым проходом). От чего зависит: engine.rs (spreads, queued),
//! signal_types.rs (State), venue_ticker.rs.
//! Настройки: нет.

use std::collections::HashSet;

use crate::core::types::{Asset, Cash, Direction, VenueId};
use crate::gateway::feed_health::On;

use super::engine::{Core, lk, rd};
use super::signal_types::State;

/// Направление касается площадки (покупка или продажа на ней). Ошибок нет.
fn on(d: &Direction, v: &VenueId) -> bool {
    &d.buy_on == v || &d.sell_on == v
}

/// Пары направления на площадке: монета и валюта её стороны. Ошибок нет.
fn sides(d: &Direction, v: &VenueId) -> Vec<(Asset, Cash)> {
    let buy = (&d.buy_on == v).then_some(&d.buy_cash);
    let sell = (&d.sell_on == v).then_some(&d.sell_cash);
    buy.into_iter().chain(sell).map(|c| (d.asset.clone(), c.clone())).collect()
}

/// Пары площадки, нужные торговле сейчас. Принимает: ядро, площадку. Возвращает: множество пар площадки.
/// Ошибок нет.
pub fn needed(core: &Core, venue: &VenueId) -> HashSet<On> {
    let mut pairs: Vec<(Asset, Cash)> = rd(&core.inner.spreads)
        .iter()
        .filter(|(d, s)| {
            on(d, venue)
                && matches!(
                    s.state,
                    State::Holding | State::Candidate | State::FundsWait { .. }
                )
        })
        .flat_map(|(d, _)| sides(d, venue))
        .collect();
    pairs.extend(
        lk(&core.inner.queued)
            .iter()
            .flat_map(|d| sides(d, venue)),
    );
    pairs
        .into_iter()
        .map(|(a, cash)| (super::venue_ticker::ticker_on(core, &a, venue), cash))
        .collect()
}
