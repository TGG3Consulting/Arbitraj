//! Файл: core/venue_ticker.rs
//! Что делает: решение 211 (Тигран, 07.11.2026: «метчить монеты только по адресам … сквозную»): ЕДИНСТВЕННЫЙ
//! переводчик между монетой ядра (адрес контракта в её сети + показное имя) и монетой площадки (тот же адрес + тикер этой
//! площадки). Биржи знают монету только по своему тикеру (WS-стакан по символу пары, ордер, вывод, адрес депозита,
//! статусы, балансы, события аккаунта — исследование A 07.11); адрес приходит лишь из их справочника сетей. Связь
//! «тикер площадки ↔ адрес» строит справочник (registry_build.rs → Presence::ticker), карты держит ticker_index.rs.
//! В шлюз монета уходит через on_venue (тикер площадки, адрес тот же); всё, что приходит от площадки с её тикером
//! (стакан, пара, баланс, перевод, делистинг, затраты в монете), переводится в монету ядра через asset_by_venue_ticker.
//! Монета без присутствия на площадке (котируемая монета площадки, монета газа сети, монеты venue.price_assets, монета вне справочника) — как есть.
//! Кто вызывает: core (subscribe, tick и все вызовы шлюза с монетой — фаза 2a решения 211).
//! От чего зависит: ticker_index.rs (карты), engine.rs.
//! Настройки: нет.

use crate::core::types::{Asset, VenueId};

use super::engine::{Core, rd};
use super::ticker_index::TickerIndex;

impl TickerIndex {
    /// Тикер монеты на площадке. Принимает: монету (ядра или площадки), площадку. Возвращает: тикер площадки; монета
    /// без адреса или без присутствия на площадке — её собственный тикер. Ошибок нет.
    pub fn ticker_on(&self, asset: &Asset, venue: &VenueId) -> String {
        self.venue_ticker
            .get(&(venue.clone(), asset.clone()))
            .map(|(ticker, _)| ticker.clone())
            .unwrap_or_else(|| asset.ticker.clone())
    }

    /// Монета для вызова площадки: тот же адрес, тикер площадки. Ошибок нет.
    pub fn on_venue(&self, asset: &Asset, venue: &VenueId) -> Asset {
        Asset {
            chain: asset.chain.clone(),
            ticker: self.ticker_on(asset, venue),
            contract: asset.contract,
        }
    }
}

/// Монета для вызова площадки (тикер площадки, адрес тот же). Ошибок нет.
pub fn on_venue(core: &Core, asset: &Asset, venue: &VenueId) -> Asset {
    rd(&core.inner.tickers).on_venue(asset, venue)
}

/// Тикер монеты на площадке — для стакана, пары и балансов площадки (MarketState хранит их по тикеру площадки).
/// Ошибок нет.
pub fn ticker_on(core: &Core, asset: &Asset, venue: &VenueId) -> String {
    rd(&core.inner.tickers).ticker_on(asset, venue)
}

/// Монета ядра (адрес, показное имя) по тикеру площадки. None — такой монеты площадки в справочнике нет. Ошибок нет.
pub fn asset_by_venue_ticker(core: &Core, venue: &VenueId, ticker: &str) -> Option<Asset> {
    rd(&core.inner.tickers).get(venue, ticker)
}

/// Ключ баланса монеты у площадки (контракт Venue::balance): у DEX — адрес контракта «0x…» (фаза 2b: DEX ищет монету по
/// адресу; монета без адреса — её тикер), у биржи — её тикер монеты. Ошибок нет.
pub fn balance_key(core: &Core, asset: &Asset, venue: &VenueId) -> String {
    let dex = rd(&core.inner.kinds)
        .iter()
        .any(|(v, k)| v == venue && *k == crate::gateway::contract::VenueKind::Dex);
    match asset.contract {
        Some(a) if dex => format!("{a:#x}"),
        _ => ticker_on(core, asset, venue),
    }
}

/// Монета из события площадки (баланс, перевод) — в монету ядра: тикер площадки известен справочнику и адрес не
/// противоречит — монета ядра (адрес, показное имя); деньги площадки (venue.quote_asset; решение 770 — любая валюта её списка) без адреса —
/// с адресом USDT ядра (тот же, что в ожиданиях перегона USDT, cash_return.rs; второе ревью 211, п.1), если сеть события
/// однозначна (quote_multi_chain); иначе как есть
/// (BNB, монета вне справочника). Ошибок нет.
pub fn asset_back(core: &Core, venue: &VenueId, asset: Asset) -> Asset {
    let idx = rd(&core.inner.tickers);
    let mut matches = idx.book_assets(venue, &asset.ticker).filter(|known| {
        asset
            .contract
            .is_none_or(|addr| known.contract == Some(addr))
            && asset
                .chain
                .as_ref()
                .is_none_or(|chain| known.chain.as_ref() == Some(chain))
    });
    let first = matches.next();
    // Биржевое событие без сети может относиться к нескольким контрактам.
    // Сохраняем исходную идентичность до получения однозначной привязки.
    if let Some(c) = first {
        return if matches.next().is_none() { c } else { asset };
    }
    drop(idx);
    if asset.contract.is_none()
        && super::quotes::is_money(core, venue, &asset.ticker)
        && !quote_multi_chain(core, venue, &asset)
        && let Some(chain) = super::chain_rec::quote_net(core, venue, &asset)
        && let Ok(a) = money_addr(core, venue, chain.as_ref(), &asset.ticker)
    {
        // Решение 416 (ревью С-2): сеть — исходной монеты (не теряется); решение 532 — в новой базе явная (quote_net).
        return Asset {
            chain,
            ticker: asset.ticker,
            contract: Some(a),
        };
    }
    asset
}

/// Адрес денег события в сети: основная валюта биржи без списка — валюта сети, как раньше; остальное — своей валюты
/// (registry_chains::cash_of). Ошибки: текст — адрес не известен.
fn money_addr(core: &Core, venue: &VenueId, chain: Option<&crate::core::types::ChainId>, ticker: &str) -> Result<alloy_primitives::Address, String> {
    let s = &core.inner.deps.settings;
    let at = crate::settings::read::At { venue: Some(&venue.0), coin: None };
    if !crate::settings::venue_quotes::is_set(s, &venue.0) && crate::settings::venue_quotes::base(s, at).is_ok_and(|q| q == ticker) {
        return super::registry_chains::usdt_of(core, chain);
    }
    super::registry_chains::cash_of(core, chain, ticker)
}

/// Аудит Base/Ethereum: событие без сети, а у биржи котируемая монета в справочнике сетей есть в нескольких сетях (USDT
/// на BSC и Base) — сеть события неизвестна, адрес USDT сети по умолчанию не подставляется (как неоднозначность
/// тикера выше): событие остаётся как есть, сверка — по хешу (credit_event.rs). Событие с сетью — не неоднозначно.
/// Принимает: ядро, биржу, монету события. Ошибок нет.
fn quote_multi_chain(core: &Core, venue: &VenueId, asset: &Asset) -> bool {
    if asset.chain.is_some() {
        return false;
    }
    let nets = rd(&core.inner.networks);
    let chains = nets
        .get(venue)
        .map(|rows| {
            rows.iter()
                .filter(|i| i.asset.ticker == asset.ticker && i.asset.contract.is_some())
                .map(|i| i.asset.chain.clone())
                .collect::<std::collections::HashSet<_>>()
        })
        .unwrap_or_default();
    chains.len() > 1
}

/// Имя в ответе площадки (затрата «в монете», fee_asset, баланс) — в имя ядра: тикер этой монеты на площадке →
/// показное имя монеты ядра; иное (USDT, BNB, другие монеты) — как есть. Принимает: монету ядра, площадку, имя.
/// Ошибок нет.
pub fn name_back(core: &Core, asset: &Asset, venue: &VenueId, name: &str) -> String {
    let on = ticker_on(core, asset, venue);
    if name == on {
        asset.ticker.clone()
    } else {
        name.to_string()
    }
}

/// Затраты площадки по монете — имена в имена ядра (name_back). Ошибок нет.
pub fn costs_back(
    core: &Core,
    asset: &Asset,
    venue: &VenueId,
    costs: Vec<crate::core::types::Cost>,
) -> Vec<crate::core::types::Cost> {
    rename_costs(costs, &ticker_on(core, asset, venue), &asset.ticker)
}

/// Затраты с именем `from` (тикер площадки) — на имя `to` (имя ядра); иные — как есть. Чистая функция (DirCtx уже
/// знает тикер площадки в Presence::ticker — ядро не нужно). Ошибок нет.
pub fn rename_costs(
    costs: Vec<crate::core::types::Cost>,
    from: &str,
    to: &str,
) -> Vec<crate::core::types::Cost> {
    costs
        .into_iter()
        .map(|mut c| {
            if c.asset == from {
                c.asset = to.to_string();
            }
            c
        })
        .collect()
}

/// Котировка площадки — в монету ядра: Quote.asset — монета ядра, затраты в монете — имя ядра. Ошибок нет.
pub fn quote_back(
    core: &Core,
    asset: &Asset,
    venue: &VenueId,
    mut q: crate::core::types::Quote,
) -> crate::core::types::Quote {
    q.costs = costs_back(core, asset, venue, std::mem::take(&mut q.costs));
    q.asset = asset.clone();
    q
}

impl super::dirctx::DirCtx {
    /// Решение 211: монета для вызова площадки A — её тикер (Presence::ticker), адрес монеты ядра. Ошибок нет.
    pub fn on_a(&self) -> Asset {
        Asset {
            chain: self.dir.asset.chain.clone(),
            ticker: self.a.ticker.clone(),
            contract: self.dir.asset.contract,
        }
    }

    /// Решение 211: монета для вызова площадки B (как on_a). Ошибок нет.
    pub fn on_b(&self) -> Asset {
        Asset {
            chain: self.dir.asset.chain.clone(),
            ticker: self.b.ticker.clone(),
            contract: self.dir.asset.contract,
        }
    }
}
