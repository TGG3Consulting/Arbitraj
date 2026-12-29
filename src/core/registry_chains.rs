//! Файл: core/registry_chains.rs
//! Что делает: решение 430 (шаг 2 двух сетей) — справочник монет по сетям. Площадки DEX делятся на группы по сети
//! (канонический вид core/chain.rs: сеть по умолчанию — None); справочник собирается отдельно для каждой сети: все
//! биржи + площадки DEX этой сети, записи сетей бирж этой сети (Asset.chain записи справочника сетей), свой USDT, своя
//! нативная монета. Монете справочника ставится сеть группы — DEX-присутствие получают только площадки DEX её сети,
//! направления несут сеть в монете. Одна группа (одна площадка DEX или все в одной сети) — входы прежние, без копий
//! справочника сетей (решение 129): поведение BSC как раньше.
//! Решение 489: в группы входят только площадки DEX в игре (core/chain_play.rs in_play: зарегистрирована и venue.enabled = да
//! или её держат идущие сделки) — то же понятие, что у привязки записей к сети (net_chain.rs); выключенная площадка без
//! сделок группы не даёт. Вызывающие передают реестр (chain::dexes); DEX-присутствие — только у включённых
//! (rebuild_build.rs held_only).
//! Решение 760: сеть по умолчанию с выключенной DEX справочник не собирает, если включена другая (without_idle_default).
//! USDT сети по умолчанию — Inner.usdt (как раньше), других сетей — Inner.usdt_other (по справочникам бирж этой сети;
//! биржи отдают адреса по сетям — шаг 3 плана). Решение 770: адреса других валют списков бирж — Inner.cash_addr (cash_other, cash_of).
//! Кто вызывает: core/rebuild_build.rs (сборка), core/rebuild.rs (USDT других сетей), core/subscribe.rs (USDT площадки
//! DEX), core/transfer_tax.rs.
//! От чего зависит: core/chain.rs, core/chain_play.rs, registry_build.rs (Networks, usdt_address), unsettled.rs, engine.rs.
//! Настройки: dex.chain, dex.default_chain, venue.enabled (через chain.rs).

use std::collections::HashMap;
use std::sync::Arc;

use alloy_primitives::Address;

use crate::core::types::{ChainId, VenueId};

use super::engine::{Core, lk, rd};
use super::quotes::Quotes;
use super::registry_build::Networks;

/// Группа площадок DEX одной сети (tag — канонический вид сети: None — сеть по умолчанию).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub tag: Option<ChainId>,
    pub dex: Vec<VenueId>,
}

/// Что делает: площадки DEX по сетям. Группа сети по умолчанию есть всегда (первой; у бирж без DEX — пустая): монеты бирж
/// без сети (справочник сетей бирж до шага 3) собираются в ней. Площадка DEX, чью сеть не прочитать (dex.chain,
/// dex.default_chain при двух сетях), ни в одну группу не входит — DEX-присутствия у неё нет (причина — в журнале
/// подписки и в «Проверить подключение»). Одна площадка DEX — группа по умолчанию с ней, без чтения настроек.
/// Решение 489: площадка не в игре (выключена и сделок нет, chain_play::in_play) ни в одну группу не входит.
/// Принимает: ядро, площадки DEX (по порядку реестра). Возвращает: группы. Ошибок нет.
pub fn groups(core: &Core, dex: &[VenueId]) -> Vec<Group> {
    let mut out = vec![Group {
        tag: None,
        dex: vec![],
    }];
    for v in dex {
        if !super::chain_play::in_play(core, v) {
            continue;
        }
        let Ok(tag) = super::chain::tag_of_dex(core, v) else {
            continue;
        };
        match out.iter_mut().find(|g| g.tag == tag) {
            Some(g) => g.dex.push(v.clone()),
            None => out.push(Group {
                tag,
                dex: vec![v.clone()],
            }),
        }
    }
    out
}

/// Что делает: решение 760 — выключенной сети по умолчанию в справочнике нет. Старая база на сервере другой сети (бот
/// Base, бот Ethereum): площадка DEX сети по умолчанию выключена, а её монеты (BSC) собирались и подписывались у бирж.
/// Группа сети по умолчанию убирается, если в ней нет площадки DEX в игре, у другой сети есть включённая площадка (`on`)
/// и ни одна незавершённая сделка не идёт по монете без сети. Иначе группы прежние (BSC включена; сетей с включённой DEX
/// нет — биржа ↔ биржа без DEX). Принимает: ядро, группы (groups), включённые площадки DEX. Возвращает: группы. Ошибок
/// нет. Замки: unsettled (копия), затем deals — не вложенно.
pub fn without_idle_default(core: &Core, mut groups: Vec<Group>, on: &[VenueId]) -> Vec<Group> {
    let idle = groups.iter().any(|g| g.tag.is_none() && g.dex.is_empty());
    let other = groups
        .iter()
        .any(|g| g.tag.is_some() && g.dex.iter().any(|v| on.contains(v)));
    if idle && other && !default_deals(core) {
        groups.retain(|g| g.tag.is_some());
    }
    groups
}

/// Есть ли незавершённая сделка по монете без сети (сеть по умолчанию). Ошибок нет.
fn default_deals(core: &Core) -> bool {
    let ids = super::unsettled::ids(core);
    let deals = lk(&core.inner.deals);
    ids.iter()
        .any(|id| deals.get(id).is_some_and(|d| d.direction.asset.chain.is_none()))
}

/// Что делает: справочник сетей бирж только для сети `tag` (запись справочника — Asset.chain). Принимает: справочник,
/// сеть. Возвращает: новый справочник (копии только отфильтрованных списков). Ошибок нет.
pub fn nets_of(nets: &Networks, tag: Option<&ChainId>) -> Networks {
    nets.iter()
        .map(|(v, l)| {
            let f: Vec<_> = l
                .iter()
                .filter(|i| i.asset.chain.as_ref() == tag)
                .cloned()
                .collect();
            (v.clone(), Arc::new(f))
        })
        .collect()
}

/// Что делает: адреса USDT сетей не по умолчанию — из справочников сетей бирж этой сети (registry_build::usdt_address_in;
/// записи сети — по Asset.chain, решение 431).
/// Сеть, по которой биржи адреса не дали или чья валюта (dex.net_currency) не задана, — без записи. Принимает: ядро, группы, справочник сетей, котируемые монеты бирж.
/// Возвращает: сеть → адрес. Ошибок нет.
pub fn usdt_other(
    core: &Core,
    groups: &[Group],
    nets: &Networks,
    quote: &HashMap<VenueId, Quotes>,
) -> HashMap<ChainId, Address> {
    let mut out = HashMap::new();
    for g in groups {
        if let Some(c) = &g.tag
            && let Ok(cur) = super::net_cash::of_tag(core, Some(c))
            && let Ok(a) = super::registry_build::usdt_address_in(nets, quote, Some(c), &cur)
        {
            out.insert(c.clone(), a);
        }
    }
    out
}

/// Адреса денег бирж по сети и тикеру, кроме валюты самой сети (Inner.cash_addr).
pub type CashAddr = HashMap<(Option<ChainId>, String), Address>;

/// Что делает: решение 770 — адреса валют списка в каждой сети групп, по справочникам сетей бирж (usdt_address_in: биржи обязаны
/// сходиться). Валюта самой сети — в Inner.usdt и usdt_other. Списка нет ни у одной биржи — пусто, справочник не проходится.
/// Принимает: ядро, группы, справочник сетей, валюты бирж. Адреса нет или биржи расходятся — без записи. Ошибок нет.
pub fn cash_other(core: &Core, groups: &[Group], nets: &Networks, quote: &HashMap<VenueId, Quotes>) -> CashAddr {
    let mut out = HashMap::new();
    let listed = quote.values().filter(|q| q.money.len() > 1 || q.list.iter().any(|(c, _)| !c.is_base()));
    let all: std::collections::BTreeSet<&String> = listed.flat_map(|q| q.list.iter().map(|(_, t)| t)).collect();
    if all.is_empty() {
        return out;
    }
    for g in groups {
        let own = super::net_cash::of_tag(core, g.tag.as_ref()).ok();
        for t in all.iter().filter(|t| own.as_ref() != Some(**t)) {
            if let Ok(a) = super::registry_build::usdt_address_in(nets, quote, g.tag.as_ref(), t) {
                out.insert((g.tag.clone(), t.to_string()), a);
            }
        }
    }
    out
}

/// Что делает: адрес денег `ticker` в сети (решение 770): валюта самой сети — usdt_of, другая — по справочникам бирж (cash_other).
/// Принимает: ядро, сеть (None — сеть по умолчанию), тикер. Ошибки: текст — адрес не известен.
pub fn cash_of(core: &Core, tag: Option<&ChainId>, ticker: &str) -> Result<Address, String> {
    if super::net_cash::of_tag(core, tag).is_ok_and(|own| own == ticker) {
        return usdt_of(core, tag);
    }
    let found = rd(&core.inner.cash_addr).get(&(tag.cloned(), ticker.to_string())).copied();
    found.ok_or_else(|| {
        let net = tag.map_or("по умолчанию".to_string(), |c| c.0.clone());
        format!("адрес {ticker} в сети {net} не известен: биржи его не сообщили или дают разные")
    })
}

/// Что делает: адрес USDT сети (None — сеть по умолчанию: Inner.usdt, как раньше). Принимает: ядро, сеть.
/// Возвращает: адрес. Ошибки: текст — адрес USDT сети ещё не известен (причина).
pub fn usdt_of(core: &Core, tag: Option<&ChainId>) -> Result<Address, String> {
    match tag {
        None => rd(&core.inner.usdt).clone(),
        Some(c) => rd(&core.inner.usdt_other).get(c).copied().ok_or_else(|| {
            format!("ни одна биржа не сообщила адрес котируемой монеты в сети {c}")
        }),
    }
}
