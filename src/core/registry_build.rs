//! Файл: core/registry_build.rs
//! Что делает: сборка справочника монет (core/registry.rs) из сетей бирж, рынка и пулов DEX: присутствие на каждой
//! бирже и — только для монет подписки DEX (core/subscribe.rs cex_pair) — на каждой DEX; адрес USDT в BSC по справочникам бирж.
//! Кто вызывает: core/rebuild.rs, tests/core_dex_subscription.rs.
//! От чего зависит: registry.rs (CoinEntry, Presence), quotes.rs (валюты биржи), presence.rs, market_state.rs, intermediate.rs, gateway/contract.
//! Настройки: нет своих.

use std::collections::{BTreeMap, HashMap};

use alloy_primitives::Address;

use crate::core::types::{Asset, CoinNetworkInfo, Pool, VenueId};
use crate::gateway::contract::VenueKind;

use super::market_state::MarketState;
use super::quotes::Quotes;
use super::registry::{CoinEntry, Presence};

/// Справочник сетей бирж: биржа → её сети. Списки за `Arc` (решение 129): снимок для пересборки справочника монет
/// — копия указателей, без копии тысяч записей MEXC и без удержания блокировки сетей во время сборки.
pub type Networks = HashMap<VenueId, std::sync::Arc<Vec<CoinNetworkInfo>>>;

/// Входные данные сборки справочника.
pub struct Inputs<'a> {
    /// Площадки из реестра шлюза (только включённые) и их вид.
    pub venues: &'a [(VenueId, VenueKind)],
    /// Справочник сетей каждой биржи (coin_networks).
    pub networks: &'a Networks,
    /// Адрес USDT в BSC (см. usdt_address).
    pub usdt: Option<Address>,
    /// Валюты каждой биржи (quotes.rs; без списка — одна venue.quote_asset): за них она торгует, сами в справочник не входят.
    pub quote: &'a HashMap<VenueId, Quotes>,
    /// Название сети BSC у каждой биржи (venue.bsc_network): отличает «нет сети BSC» от «сеть BSC есть,
    /// адреса контракта нет» (presence.rs). Нет биржи в списке — различить нельзя, причина «нет сети BSC».
    pub bsc_network: &'a HashMap<VenueId, String>,
    /// Свежесть справочника пар каждой биржи (pairs_fresh::check): Err — текст причины. Нет биржи — не проверено,
    /// по её парам не торгуем.
    pub pairs_fresh: &'a HashMap<VenueId, Result<(), String>>,
    pub market: &'a MarketState,
    /// Допуск пула (blacklist::pool_admission с настройками).
    pub pool_ok: &'a dyn Fn(&Pool) -> Result<(), String>,
    /// Промежуточные монеты по каждой площадке DEX (intermediate.rs, решение 52).
    pub intermediate: &'a HashMap<VenueId, super::intermediate::Intermediate>,
    /// Решение 211 (ревью К1): нативная монета сети и её обёртка (native.rs, решение 62); None — не задана.
    pub native: Option<&'a super::native::Native>,
}

/// Адрес USDT в BSC: из справочника бирж (котируемая монета в сети BSC — сети по умолчанию; решение 431: только записи
/// без сети, запись другой сети — с Asset.chain, core/net_chain.rs).
/// Решение 530: монета — валюта сети `cur` (раньше — зашитый USDT). Принимает: справочник, котируемые монеты бирж,
/// валюту сети. Возвращает: адрес; Err — ни одна биржа его не дала или биржи расходятся (тогда DEX не торгуется).
pub fn usdt_address(
    networks: &Networks,
    quote: &HashMap<VenueId, Quotes>,
    cur: &str,
) -> Result<Address, String> {
    usdt_address_in(networks, quote, None, cur)
}

/// Что делает: адрес валюты сети `cur` в сети `tag` (решения 431, 530) — только записи справочника этой сети (Asset.chain = tag).
/// Принимает: справочник, котируемые монеты бирж, сеть (None — сеть по умолчанию), валюту сети. Возвращает: адрес.
/// Ошибки: текст — ни одна биржа его не дала или биржи расходятся.
pub fn usdt_address_in(
    networks: &Networks,
    quote: &HashMap<VenueId, Quotes>,
    tag: Option<&crate::core::types::ChainId>,
    cur: &str,
) -> Result<Address, String> {
    let mut found: Vec<(VenueId, Address)> = vec![];
    for (v, list) in networks {
        let Some(q) = quote.get(v) else { continue };
        // Решение 530: только биржи, торгующие за валюту `cur` (решение 770: она в их списке).
        if !q.trades(cur) {
            continue;
        }
        for i in list
            .iter()
            .filter(|i| i.asset.ticker == cur && i.asset.chain.as_ref() == tag)
        {
            if let Some(a) = i.asset.contract {
                found.push((v.clone(), a));
            }
        }
    }
    match found.first() {
        None => Err(match tag {
            None => format!(
                "ни одна биржа не сообщила адрес котируемой монеты ({cur}) в сети по умолчанию"
            ),
            Some(c) => {
                format!("ни одна биржа не сообщила адрес котируемой монеты ({cur}) в сети {c}")
            }
        }),
        Some((_, a)) if found.iter().all(|(_, b)| b == a) => Ok(*a),
        Some(_) => Err(match tag {
            None => format!("биржи дают разные адреса {cur} в сети по умолчанию: {found:?}"),
            Some(c) => format!("биржи дают разные адреса {cur} в сети {c}: {found:?}"),
        }),
    }
}

/// Собирает справочник. Монеты бирж группируются по адресу контракта в BSC (решение 211: монета — адрес; тикер у
/// каждой площадки свой — Presence::ticker); монеты без адреса остаются в справочнике с причиной (их видно на экране
/// «Монеты»), по записи на биржу. Ошибок нет.
pub fn build(inp: &Inputs) -> Vec<CoinEntry> {
    build_part(inp, Part::All)
}

/// Какую часть справочника собирать (решение 131, coin_book.rs).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Part {
    /// Все монеты.
    All,
    /// Рабочие: хотя бы у одной сети монеты на бирже есть адрес контракта.
    Live,
    /// Неподвижные: адреса контракта нет ни в одной сети монеты на бирже.
    Inert,
}

/// Собирает часть справочника (как build, только монеты этой части; у неподвижных монет запись — по бирже, адреса
/// нет, поэтому части не пересекаются и вместе дают то же, что build). Ошибок нет.
pub fn build_part(inp: &Inputs, part: Part) -> Vec<CoinEntry> {
    // ключ: адрес контракта или «тикер@биржа» (у монеты без адреса) → (адрес, присутствия бирж)
    let mut coins: BTreeMap<String, (Option<Address>, Vec<Presence>)> = BTreeMap::new();
    for (venue, _) in inp.venues.iter().filter(|(_, k)| *k == VenueKind::Cex) {
        let Some(list) = inp.networks.get(venue) else {
            continue;
        };
        let quote = inp.quote.get(venue);
        let mut by_ticker: BTreeMap<&str, Vec<&CoinNetworkInfo>> = BTreeMap::new();
        // Решение 770: деньги биржи — весь её список и валюты сетей — монетами не торгуются.
        for i in list.iter().filter(|i| quote.is_none_or(|q| !q.money.contains(&i.asset.ticker))) {
            by_ticker
                .entry(i.asset.ticker.as_str())
                .or_default()
                .push(i);
        }
        for (ticker, nets) in by_ticker {
            let live = nets.iter().any(|i| i.asset.contract.is_some());
            if (part == Part::Live && !live) || (part == Part::Inert && live) {
                continue;
            }
            let bsc = inp.bsc_network.get(venue).map(String::as_str);
            let fresh = inp.pairs_fresh.get(venue).cloned().unwrap_or_else(|| {
                Err(format!(
                    "{}: свежесть справочника пар не проверена",
                    venue.0
                ))
            });
            let p = super::presence::cex(venue, ticker, &nets, bsc, &fresh, quote, inp.market);
            let contract = p.info.as_ref().and_then(|i| i.asset.contract);
            // Решение 211: ключ — только адрес. Один адрес под разными тикерами у разных бирж — одна монета (у каждой
            // биржи свой тикер в Presence); один тикер с разными адресами — разные монеты.
            let key = contract
                .map(|a| a.to_string())
                .unwrap_or_else(|| format!("{}@{}", ticker, venue.0));
            coins.entry(key).or_insert((contract, vec![])).1.push(p);
        }
    }
    let dex: Vec<&VenueId> = inp
        .venues
        .iter()
        .filter(|(_, k)| *k == VenueKind::Dex)
        .map(|(v, _)| v)
        .collect();
    coins
        .into_values()
        .map(|(contract, presence)| {
            // Ревью К1: нативная монета биржи (адрес обёртки по решению 62) и BEP20-токен обёртки — разные активы;
            // токен исключается, показное имя — тикер нативной (registry_native.rs). Делится ДО выбора тикера на бирже
            // (второе ревью 211, п.2): нативная и токен на ОДНОЙ бирже — не конфликт тикеров, торгуется нативная.
            let mut presence = presence;
            let native = super::registry_native::split(&mut presence, contract, inp.native);
            // Решение 211: один тикер на биржу (правило выбора — registry_merge.rs) и показное имя монеты.
            let mut presence = super::registry_merge::one_per_venue(presence);
            let asset = Asset {
                chain: None,
                ticker: native.unwrap_or_else(|| super::registry_merge::display_ticker(&presence)),
                contract,
            };
            // DEX ищет пулы только монет своей подписки (core/subscribe.rs: то же условие, cex_pair) — у остальных
            // DEX-присутствия нет: «нет пула с USDT» им не ставится (решение 61).
            let searched = super::subscribe::cex_pair(&presence, inp.venues, inp.market);
            if let Some(token) = asset.contract.filter(|_| searched) {
                for v in &dex {
                    presence.push(super::presence::dex(v, token, &asset.ticker, inp));
                }
            }
            CoinEntry {
                asset,
                presence,
                block: None,
                problem: None,
                wait: None,
                cex_cex: None,
                cex_cex_off: vec![],
                cex_cex_deny: vec![],
            }
        })
        .collect()
}
