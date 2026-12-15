//! Файл: core/day_pair_cycle.rs
//! Что делает: сеть в id пары итога дня, дневного лимита убытка и просадки (решение 414) — у направлений с площадкой
//! DEX (биржа → DEX, DEX → биржа, DEX ↔ DEX) пара своя у каждой сети (аудит Base/Ethereum 28.11.2026: убыток циклов
//! BSC ставил на паузу циклы Base, слепок просадки «DEX → биржа» читал кошелёк bsc_dex и для сделок Base).
//! id пары: у площадки DEX сети по умолчанию — прежний («mexc:dex_cex», «dex_dex»; правило решения 430: ключи сети по
//! умолчанию прежние — учёт дня, паузы, слепки и сбросы в SQLite переносить не нужно); у другой сети — «<id>@<сеть>»
//! («mexc:dex_cex@base», «dex_dex@base»). «Биржа → биржа» — без сети (деньги — на бирже покупки, одни на все сети);
//! решение 534: в новой базе и «биржа → биржа» — пара своей сети («mexc:cex_cex@base», with_net), пар без сети нет.
//! Значение лимита — по-прежнему область настроек без сети (settings/venue_dir.rs: «mexc:dex_cex», «dex_dex» — один
//! набор на все циклы, Тигран 09.11); второй шаг чтения — площадка пары (у циклов — DEX этой сети), затем вся система.
//! Кто вызывает: core/day_pair.rs (разбор, подписи, площадка пары, пары площадки), core/drawdown_ledger.rs,
//! core/drawdown_fact.rs.
//! От чего зависит: core/chain.rs (сеть площадки DEX, площадка DEX сети), settings/venue_dir.rs (DirKind, id).
//! Настройки: dex.chain, dex.default_chain (через chain.rs).

use crate::core::types::{ChainId, VenueId};
use crate::settings::venue_dir::DirKind;

use super::engine::Core;

/// Что делает: id пары с сетью. Принимает: id пары без сети (как область настроек), тип, сеть площадки DEX в
/// каноническом виде (None — сеть по умолчанию). Возвращает: id без изменений у сети по умолчанию и у «биржа →
/// биржа», иначе «<id>@<сеть>». Ошибок нет.
pub fn with_chain(base: String, kind: DirKind, chain: Option<&ChainId>) -> String {
    match chain {
        Some(c) if kind != DirKind::CexCex => format!("{base}@{}", c.0),
        _ => base,
    }
}

/// Что делает: решение 534 — id пары с сетью для любого типа (новая база: и «биржа → биржа» — пара своей сети).
/// Принимает: id пары без сети, сеть (None — без изменений). Возвращает: «<id>@<сеть>» или id. Ошибок нет.
pub fn with_net(base: String, chain: Option<&ChainId>) -> String {
    match chain {
        Some(c) => format!("{base}@{}", c.0),
        None => base,
    }
}

/// Что делает: сеть площадки DEX в каноническом виде для id пары. Принимает: ядро, площадку DEX. Возвращает: None у
/// сети по умолчанию и когда сеть площадки не прочитать (как до аудита). Ошибок нет.
pub fn tag(core: &Core, dex: &VenueId) -> Option<ChainId> {
    super::chain::tag_of_dex(core, dex).ok().flatten()
}

/// Что делает: id пары без сети и сеть. Принимает: id пары. Возвращает: (id без сети, сеть — None у сети по умолчанию).
/// Ошибок нет.
pub fn split(p: &str) -> (&str, Option<&str>) {
    match p.rsplit_once('@') {
        Some((base, c)) if !c.trim().is_empty() && !base.is_empty() => (base, Some(c)),
        _ => (p, None),
    }
}

/// Что делает: сеть пары (None — сеть по умолчанию или пара без сети). Принимает: id пары. Ошибок нет.
pub fn chain_of(p: &str) -> Option<&str> {
    split(p).1
}

/// Что делает: площадка DEX сети пары (второй шаг чтения лимита циклов, журнал, уведомления, площадка покупки
/// просадки). Принимает: ядро, сеть пары (None — сеть по умолчанию). Возвращает: площадку; None — DEX сети нет.
/// Ошибок нет.
pub fn dex(core: &Core, chain: Option<&str>) -> Option<VenueId> {
    match chain {
        // Решение 430: DEX сети по умолчанию (бывшая «первая DEX»; одна DEX — она).
        None => super::chain::default_dex(core),
        Some(c) => super::chain::dex_of(
            &core.inner.deps.settings,
            &super::chain::dexes(core),
            Some(&ChainId(c.to_string())),
        )
        .ok(),
    }
}

/// Что делает: сети площадок DEX реестра не по умолчанию (для пар биржи с DEX каждой сети). Принимает: ядро.
/// Возвращает: сети по порядку реестра, без повторов. Ошибок нет.
pub fn other_chains(core: &Core) -> Vec<ChainId> {
    let mut out: Vec<ChainId> = Vec::new();
    for v in super::chain::dexes(core) {
        if let Some(c) = tag(core, &v)
            && !out.contains(&c)
        {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
#[path = "day_pair_cycle_tests.rs"]
mod tests;
