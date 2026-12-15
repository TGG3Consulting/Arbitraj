//! Файл: core/net_limits.rs
//! Что делает: решение 534 (шаг 9 плана сетей; решение 516 п. 1, 517 п. 6) — «вкладка сети» для лимитов: площадка DEX
//! сети направления, пары итога дня или сети по id. Значение лимита сети читает settings/net_read.rs (направление →
//! площадка → вкладка сети → вся система). Старая база (живая база BSC): сеть не ищется вовсе (None) — чтение лимитов
//! прежнее, без лишних операций. Новая база: сеть направления — сеть его денег (usdt_chain::of_dir — в новой базе это
//! сеть монеты, решения 532, 533): площадка DEX направления — она сама; биржа ↔ биржа — площадка DEX сети монеты.
//! Ни одна сеть не особенная: списков сетей нет.
//! Кто вызывает: core/limits_parts.rs, core/venue_dir.rs, core/day_pair.rs, core/drawdown_cfg.rs, core/cycle_plan.rs,
//! core/risk_ready.rs, core/daily_net.rs.
//! От чего зависит: chain_rec.rs (метка базы), daily_venue.rs (is_dex), net_cash.rs (dex_of_tag), day_pair_cycle.rs
//! (сеть пары).
//! Настройки: нет своих (через net_cash.rs — dex.chain).

use crate::core::types::{ChainId, Direction, VenueId};

use super::engine::Core;

/// Что делает: новая ли база (лимиты сети действуют только в ней). Принимает: ядро. Ошибок нет.
pub fn on(core: &Core) -> bool {
    !super::chain_rec::legacy(&core.inner.deps.settings)
}

/// Что делает: площадка DEX сети `chain` (вкладка сети). Принимает: ядро, сеть. Возвращает: старая база — None; новая —
/// площадка или None (сети нет / не выбрать — дальше читается «вся система»). Ошибок нет.
pub fn of_chain(core: &Core, chain: Option<&ChainId>) -> Option<String> {
    if !on(core) {
        return None;
    }
    super::net_cash::dex_of_tag(core, chain).ok().map(|v| v.0)
}

/// Что делает: вкладка сети направления: сторона DEX — она сама; биржа ↔ биржа — площадка DEX сети монеты.
/// Принимает: ядро, направление. Возвращает: как of_chain. Ошибок нет.
pub fn of_dir(core: &Core, d: &Direction) -> Option<String> {
    if !on(core) {
        return None;
    }
    [&d.buy_on, &d.sell_on]
        .into_iter()
        .find(|v| super::daily_venue::is_dex(core, &v.0))
        .map(|v| v.0.clone())
        .or_else(|| of_chain(core, d.asset.chain.as_ref()))
}

/// Что делает: вкладка сети пары итога дня («bingx:cex_dex@base», «dex_dex@base», в новой базе и «bingx:cex_cex@base»).
/// Принимает: ядро, id пары. Возвращает: как of_chain; пара без сети в новой базе — None. Ошибок нет.
pub fn of_pair(core: &Core, p: &str) -> Option<String> {
    if !on(core) {
        return None;
    }
    let c = super::day_pair_cycle::chain_of(p)?;
    of_chain(core, Some(&ChainId(c.to_string())))
}

/// Что делает: вкладка сети площадки DEX (цикл DEX ↔ DEX: площадка — сама сеть). Принимает: ядро, площадку.
/// Возвращает: старая база — None; новая — площадка. Ошибок нет.
pub fn of_dex(core: &Core, v: &VenueId) -> Option<String> {
    on(core).then(|| v.0.clone())
}
