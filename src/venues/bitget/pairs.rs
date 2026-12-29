//! Файл: venues/bitget/pairs.rs
//! Что делает: снимок пар монет подписки по справочнику пар (symbols.rs): на какие стаканы подписываться,
//! каких пар нет, какие монеты торгуются (для подписки DEX в ядре) и состояние каждой пары (статус, покупка и
//! продажа через API) — событие ядру MarketEvent::SpotPairs.
//! Кто вызывает: market.rs (при подписке), pairs_watch.rs (при обновлении справочника пар).
//! От чего зависит: symbols.rs, gateway/events, core/types.
//! Настройки: нет.
//!
//! Официальная документация: Get Symbol Info GET /api/v2/spot/public/symbols (поле status: online / gray / halt /
//! offline) https://www.bitget.com/docs/catalog/classic-spot-market/classic-spot-market#get-symbol-info. Статусы пары —
//! свои коды (symbols.rs). Отдельных флагов «покупка/продажа через API» у Bitget нет: обе = «торгуется» (status online).

use chrono::{DateTime, Utc};

use crate::core::types::{Asset, Cash, Pair, VenueId};
use crate::gateway::by_pair::name;
use crate::gateway::events::{MarketEvent, SpotPairState};

use super::symbols::Symbols;

/// Снимок пар монет подписки.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Стаканы для подписки: пара и символ Bitget — пары со статусом «торгуется» (status online). Стакан нужен
    /// и паре, закрытой для API: его цена — живая цена монеты (газ, промежуточные монеты, core/convert.rs).
    pub books: Vec<(Pair, String)>,
    /// Пары, которых нет или которые не торгуются (для журнала; к основной валюте — тикер, к другой — «X/USDC»).
    pub missing: Vec<String>,
    /// Число записей подписки, где Bitget подтвердил Reality. Classic их не обслуживает.
    pub reality: usize,
    /// Монеты, которыми можно торговать через API хотя бы в одну сторону (онлайн и разрешена ключу в одну из сторон). Пары к другой
    /// валюте — только в pairs: по ним ядро решает само (core/market_state.rs).
    pub tickers: Vec<String>,
    /// Состояние каждой пары подписки, которая есть в справочнике.
    pub pairs: Vec<SpotPairState>,
}

impl Snapshot {
    /// Строит снимок по справочнику пар. Принимает: справочник, пары подписки. Ошибок нет: пара не из справочника
    /// попадает в missing и в pairs не входит.
    pub fn of_pairs(symbols: &Symbols, assets: &[Pair]) -> Option<(Self, DateTime<Utc>)> {
        let (catalog, at) = symbols.dated_catalog()?;
        Some((Self::at(&catalog, assets, std::time::Instant::now()), at))
    }

    /// То же, когда все пары — к основной валюте: тесты. Ошибок нет.
    pub fn build(symbols: &Symbols, assets: &[Asset]) -> Option<(Self, DateTime<Utc>)> {
        let pairs: Vec<Pair> = assets.iter().map(|a| Pair::new(a.clone(), Cash::Base)).collect();
        Self::of_pairs(symbols, &pairs)
    }

    pub(super) fn at(
        catalog: &super::classic_catalog::Catalogs,
        assets: &[Pair],
        now: std::time::Instant,
    ) -> Self {
        let mut s = Snapshot {
            books: vec![],
            missing: vec![],
            reality: 0,
            tickers: vec![],
            pairs: vec![],
        };
        for a in assets {
            let Some(rules) = catalog.rule(&a.ticker, a.cash(), now) else {
                if catalog.reality(&a.ticker, a.cash()) {
                    s.reality += 1;
                } else if let Some(state) = catalog.state(a, now) {
                    s.pairs.push(state);
                } else {
                    s.missing.push(a.to_string());
                }
                continue;
            };
            let p = rules.state(a);
            if p.online {
                s.books.push((a.clone(), rules.symbol.clone()));
                if (p.api_buy || p.api_sell) && p.cash.is_base() {
                    s.tickers.push(a.ticker.clone());
                }
            } else {
                s.missing.push(a.to_string());
            }
            s.pairs.push(p);
        }
        s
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

    /// Монеты, закрытые для API (онлайн, но покупка и продажа закрыты; у Bitget такого не бывает — флаги равны
    /// «торгуется») — для журнала.
    pub fn api_closed(&self) -> Vec<String> {
        self.pairs
            .iter()
            .filter(|p| p.online && !p.api_buy && !p.api_sell)
            .map(|p| name(&p.ticker, &p.cash))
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
        Some(p) if p.order_block.is_some() => p.order_block.clone().unwrap_or_default(),
        Some(p) if !p.online => format!("status {}", p.status),
        Some(p) => format!("API: покупка {}, продажа {}", yn(p.api_buy), yn(p.api_sell)),
    }
}
