//! Файл: core/ticker_units_typo.rs
//! Что делает: решение 622 (К24, хвост решения 561) — строка venue.ticker_units, тикера которой нет в справочнике этой
//! биржи (опечатка «1000FLOKY=1000» или монету сняли): число владельца тогда молча не применяется. Одна запись журнала
//! core.unit на строку; строку исправили или тикер появился — память о ней снята, новая опечатка запишется снова.
//! Сверка — на пересборке справочника (правка venue.ticker_units её толкает, rebuild_rule.rs), только память.
//! Тикер известен, если он есть в справочнике сетей биржи или в присутствии монеты: у одного контракта бывает два тикера,
//! а в присутствии виден один (решение 211).
//! Биржа без полученного справочника сетей не сверяется: её монет ещё нет — не опечатка.
//! Кто вызывает: core/rebuild.rs (после сборки монет).
//! От чего зависит: ticker_units.rs (числа), registry.rs (CoinEntry), ticker_unit.rs (Memory), deps.rs (журнал).
//! Настройки: venue.ticker_units (через ticker_units.rs).

use std::collections::{BTreeSet, HashSet};

use crate::core::types::VenueId;
use crate::gateway::contract::VenueKind;
use crate::storage::journal::Level;

use super::engine::{Core, lk};
use super::registry::CoinEntry;
use super::registry_build::Networks;

/// Что делает: строки владельца, тикеров которых биржа не знает. Принимает: тикеры строк и тикеры биржи (оба в верхнем
/// регистре). Возвращает: неизвестные по алфавиту. Ошибок нет.
pub fn unknown<'a>(rows: impl Iterator<Item = &'a String>, known: &HashSet<String>) -> BTreeSet<String> {
    rows.filter(|t| !known.contains(*t)).cloned().collect()
}

/// Что делает: тикеры, которые биржа знает (верхний регистр, см. шапку). Принимает: биржу, справочники сетей, монеты.
/// Ошибок нет.
pub fn known<'a>(v: &VenueId, nets: &Networks, coins: impl Iterator<Item = &'a CoinEntry>) -> HashSet<String> {
    let seen = coins.flat_map(|c| c.presence.iter()).filter(|p| p.venue == *v).map(|p| p.ticker.to_uppercase());
    let listed = nets.get(v).into_iter().flat_map(|n| n.iter()).map(|n| n.asset.ticker.to_uppercase());
    seen.chain(listed).collect()
}

/// Что делает: сверяет строки venue.ticker_units всех бирж со справочником и пишет новые опечатки в журнал. Принимает:
/// ядро, площадки, справочники сетей, монеты (рабочие и неподвижные). Ошибок нет.
pub(super) async fn check(
    core: &Core,
    venues: &[(VenueId, VenueKind)],
    nets: &Networks,
    coins: &[CoinEntry],
    inert: &[CoinEntry],
) {
    let mut now = HashSet::new();
    for (v, _) in venues.iter().filter(|(v, k)| *k == VenueKind::Cex && nets.contains_key(v)) {
        let rows = super::ticker_units::numbers(core, v);
        if rows.is_empty() {
            continue;
        }
        let known = known(v, nets, coins.iter().chain(inert));
        now.extend(unknown(rows.keys(), &known).into_iter().map(|t| (v.clone(), t)));
    }
    let fresh: Vec<_> = {
        let mut told = lk(&core.inner.units561.typos);
        let fresh = now.difference(&told).cloned().collect();
        *told = now;
        fresh
    };
    for (v, ticker) in fresh {
        let text = format!(
            "venue.ticker_units [{}]: тикера {ticker} на бирже нет — строка не применяется, проверьте написание (решение 622)",
            v.0
        );
        core.inner.deps.log(Level::Warn, "core.unit", Some(&v.0), text, None).await;
    }
}
