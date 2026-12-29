//! Файл: venues/phemex/pairs.rs
//! Что делает: снимок пар монет подписки по справочнику пар (symbols.rs): на какие стаканы подписываться,
//! каких пар нет, какие монеты торгуются (для подписки DEX в ядре) и состояние каждой пары (статус, покупка и
//! продажа через API) — событие ядру MarketEvent::SpotPairs.
//! Кто вызывает: market.rs (при подписке), pairs_watch.rs (при обновлении справочника пар).
//! От чего зависит: symbols.rs, gateway/events, core/types.
//! Настройки: нет.
//!
//! Официальная документация: Query product information GET /public/products
//! (https://phemex-docs.github.io/#query-product-information). Статусы пары — свои коды (symbols.rs: status равен
//! venue.pair_status_listed). Отдельных флагов «покупка/продажа через API» у Phemex нет: обе = «торгуется».

use chrono::{DateTime, Utc};

use crate::core::types::{Asset, Cash, Pair, VenueId};
use crate::gateway::by_pair::name;
use crate::gateway::events::{MarketEvent, SpotPairState};

use super::symbols::Symbols;

/// Снимок пар монет подписки.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Стаканы для подписки: пара и символ Phemex — пары со статусом «торгуется» (status = venue.pair_status_listed). Стакан нужен
    /// и паре, закрытой для API: его цена — живая цена монеты (газ, промежуточные монеты, core/convert.rs).
    pub books: Vec<(Pair, String)>,
    /// Пары, которых нет или которые не торгуются (для журнала; к основной валюте — тикер, к другой — «X/USDC»).
    pub missing: Vec<String>,
    /// Монеты, которыми можно торговать через API хотя бы в одну сторону (онлайн и разрешена ключу в одну из сторон). Пары к другой
    /// валюте — только в pairs: по ним ядро решает само (core/market_state.rs).
    pub tickers: Vec<String>,
    /// Состояние каждой пары подписки, которая есть в справочнике.
    pub pairs: Vec<SpotPairState>,
    /// Сколько стаканов помещается в каналы (cut). None — предел ещё не считался.
    pub cap: Option<usize>,
    /// Решение 770: пары к другим валютам, которым не хватило канала подписки, с причиной (cut).
    pub no_channel: Vec<(String, Cash, String)>,
}

impl Snapshot {
    /// Строит снимок по справочнику пар. Принимает: справочник, пары подписки. Ошибок нет: пара не из справочника
    /// попадает в missing и в pairs не входит.
    pub fn of_pairs(symbols: &Symbols, assets: &[Pair]) -> Self {
        let mut s = Snapshot {
            books: vec![],
            missing: vec![],
            tickers: vec![],
            pairs: vec![],
            cap: None,
            no_channel: vec![],
        };
        for a in assets {
            let Some(p) = symbols.state(a) else {
                s.missing.push(a.to_string());
                continue;
            };
            if p.online {
                if let Some(sym) = symbols.symbol_of(a) {
                    s.books.push((a.clone(), sym));
                }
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

    /// То же, когда все пары — к основной валюте: прогон записи (replay/), тесты. Ошибок нет.
    pub fn build(symbols: &Symbols, assets: &[Asset]) -> Self {
        let pairs: Vec<Pair> = assets.iter().map(|a| Pair::new(a.clone(), Cash::Base)).collect();
        Self::of_pairs(symbols, &pairs)
    }

    /// Решение 770 (К27): каналов хватает на `cap` стаканов — у пар к другой валюте за этим пределом причина для экрана. Пары к основной
    /// валюте идут вперёд при любом порядке списка ядра (критик П2.3, О1); между собой порядок прежний. Ошибок нет.
    pub fn cut(&mut self, cap: usize) {
        self.books.sort_by_key(|(p, _)| !p.cash().is_base());
        self.cap = Some(cap);
        let why = format!("нет места в каналах: {cap} из {cap}");
        let over = self.books.iter().skip(cap).filter(|(p, _)| !p.cash().is_base());
        self.no_channel = over.map(|(p, _)| (p.ticker.clone(), p.cash().clone(), why.clone())).collect();
    }

    /// Событие ядру. Принимает: площадку, когда справочник пар последний раз успешно получен (Symbols::loaded_at).
    /// Возвращает: MarketEvent::SpotPairs.
    pub fn event(&self, venue: VenueId, loaded_at: DateTime<Utc>) -> MarketEvent {
        MarketEvent::SpotPairs {
            venue,
            tickers: self.tickers.clone(),
            pairs: self.pairs.clone(),
            loaded_at,
            cut: self.no_channel.clone(),
        }
    }

    /// Монеты, закрытые для API (онлайн, но покупка и продажа закрыты; у Phemex такого не бывает — флаги равны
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
        Some(p) if !p.online => format!("status {}", p.status),
        Some(p) => format!("API: покупка {}, продажа {}", yn(p.api_buy), yn(p.api_sell)),
    }
}
