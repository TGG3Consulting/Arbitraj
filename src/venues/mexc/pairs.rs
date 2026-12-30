//! Файл: venues/mexc/pairs.rs
//! Что делает: снимок пар монет подписки по справочнику пар (symbols.rs): на какие стаканы подписываться,
//! каких пар нет, какие монеты торгуются (для подписки DEX в ядре) и состояние каждой пары (статус, покупка и
//! продажа через API) — событие ядру MarketEvent::SpotPairs.
//! Пара, на которой MEXC не примет наш тип ордера (orderTypes, решение 254), помечается причиной
//! (SpotPairState::order_block): ядро не берёт её в расчёт ни для покупки, ни для продажи.
//! Кто вызывает: market.rs (при подписке), pairs_watch.rs (при обновлении справочника пар).
//! От чего зависит: symbols.rs, order_rules.rs (через symbols.rs), gateway/events, core/types.
//! Настройки: venue.order_type — значение передают market.rs и pairs_watch.rs.
//!
//! Официальная документация: GET /api/v3/exchangeInfo (status «1 - online, 2 - Pause, 3 - offline»,
//! isSpotTradingAllowed, tradeSideType) https://www.mexc.com/api-docs/spot-v3/market-data-endpoints/exchange-information
//! и GET /api/v3/selfSymbols (пары, разрешённые нашему ключу для торговли через API)
//! https://www.mexc.com/api-docs/spot-v3/spot-account-trade/user-api-default-symbol.

use chrono::{DateTime, Utc};

use crate::core::types::{Asset, Cash, Pair, VenueId};
use crate::gateway::by_pair::name;
use crate::gateway::events::{MarketEvent, SpotPairState};

use super::symbols::Symbols;

/// Снимок пар монет подписки.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Стаканы для подписки: пара и символ MEXC — пары со статусом «торгуется» (status 1 — online). Стакан нужен
    /// и паре, закрытой для API: его цена — живая цена монеты (газ, промежуточные монеты, core/convert.rs).
    pub books: Vec<(Pair, String)>,
    /// Пары, которых нет или которые не торгуются (для журнала; к основной валюте — тикер, к другой — «X/USDC»).
    pub missing: Vec<String>,
    /// Монеты, которыми можно торговать через API хотя бы в одну сторону (онлайн и разрешена ключу в одну из сторон). Пары к другой
    /// валюте — только в pairs: по ним ядро решает само (core/market_state.rs).
    pub tickers: Vec<String>,
    /// Состояние каждой пары подписки, которая есть в справочнике.
    pub pairs: Vec<SpotPairState>,
}

impl Snapshot {
    /// Строит снимок по справочнику пар. Принимает: справочник, пары подписки, тип ордера из настройки
    /// venue.order_type (None — не задан). Ошибок нет: пара не из справочника попадает в missing и в pairs не входит.
    /// Пара, на которой MEXC не примет наш ордер (решение 254, order_block), остаётся в pairs с причиной (ядро её не
    /// считает), стакан подписывается, в tickers не входит.
    pub fn of_pairs(symbols: &Symbols, assets: &[Pair], order_type: Option<&str>) -> Self {
        let mut s = Snapshot {
            books: vec![],
            missing: vec![],
            tickers: vec![],
            pairs: vec![],
        };
        for a in assets {
            let Some(p) = symbols.state(a, order_type) else {
                s.missing.push(a.to_string());
                continue;
            };
            if p.online {
                if let Some(sym) = symbols.symbol_of(a) {
                    s.books.push((a.clone(), sym));
                }
                if (p.api_buy || p.api_sell) && p.order_block.is_none() && p.cash.is_base() {
                    s.tickers.push(a.ticker.clone());
                }
            } else {
                s.missing.push(a.to_string());
            }
            s.pairs.push(p);
        }
        s
    }

    /// То же, когда все пары — к основной валюте: прогон записи (replay/), тесты. Ошибок нет.
    pub fn build(symbols: &Symbols, assets: &[Asset], order_type: Option<&str>) -> Self {
        let pairs: Vec<Pair> = assets.iter().map(|a| Pair::new(a.clone(), Cash::Base)).collect();
        Self::of_pairs(symbols, &pairs, order_type)
    }

    /// Событие ядру. Принимает: площадку, когда справочник пар последний раз успешно получен (Symbols::loaded_at).
    /// Возвращает: MarketEvent::SpotPairs.
    pub fn event(&self, venue: VenueId, loaded_at: DateTime<Utc>) -> MarketEvent {
        MarketEvent::SpotPairs {
            venue,
            tickers: self.tickers.clone(),
            pairs: self.pairs.clone(),
            loaded_at,
            cut: vec![],
        }
    }

    /// Монеты, закрытые для API (онлайн, но не разрешены ключу, isSpotTradingAllowed = false или сторона закрыта) — для журнала.
    pub fn api_closed(&self) -> Vec<String> {
        self.pairs
            .iter()
            .filter(|p| p.online && !p.api_buy && !p.api_sell)
            .map(|p| name(&p.ticker, &p.cash))
            .collect()
    }

    /// Пары, на которых MEXC не примет наш ордер (решение 254) — причины для журнала. Ошибок нет.
    pub fn order_blocked(&self) -> Vec<String> {
        self.pairs
            .iter()
            .filter(|p| p.online)
            .filter_map(|p| p.order_block.clone())
            .collect()
    }

    /// Чем этот снимок отличается от прежнего — строки «ТИКЕР: было → стало» (для журнала). Ошибок нет.
    pub fn changes(&self, old: &Snapshot) -> Vec<String> {
        let same = |a: &SpotPairState, b: &SpotPairState| a.ticker == b.ticker && a.cash == b.cash;
        let find = |s: &Snapshot, on: &SpotPairState| s.pairs.iter().find(|p| same(p, on)).cloned();
        let mut all: Vec<&SpotPairState> = self.pairs.iter().chain(old.pairs.iter()).collect();
        all.sort_by_cached_key(|p| name(&p.ticker, &p.cash));
        all.dedup_by(|a, b| same(a, b));
        all.into_iter()
            .filter_map(|p| {
                let (a, b) = (find(old, p), find(self, p));
                (a != b).then(|| {
                    format!("{}: {} → {}", name(&p.ticker, &p.cash), describe(a.as_ref()), describe(b.as_ref()))
                })
            })
            .collect()
    }
}

/// Состояние пары коротко: «нет пары», «status N», «API: покупка да/нет, продажа да/нет». Ошибок нет.
fn describe(p: Option<&SpotPairState>) -> String {
    let yn = |b: bool| if b { "да" } else { "нет" };
    match p {
        None => "нет пары".into(),
        Some(p) if !p.online => format!("status {}", p.status),
        Some(p) if p.order_block.is_some() => format!(
            "не примет наш ордер ({})",
            p.order_block.clone().unwrap_or_default()
        ),
        Some(p) => format!("API: покупка {}, продажа {}", yn(p.api_buy), yn(p.api_sell)),
    }
}
