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

use crate::core::types::{Asset, VenueId};
use crate::gateway::events::{MarketEvent, SpotPairState};

use super::symbols::Symbols;

/// Снимок пар монет подписки.
#[derive(Debug, Clone, PartialEq)]
pub struct Snapshot {
    /// Стаканы для подписки: монета и символ Bitget — пары со статусом «торгуется» (status online). Стакан нужен
    /// и паре, закрытой для API: его цена — живая цена монеты (газ, промежуточные монеты, core/convert.rs).
    pub books: Vec<(Asset, String)>,
    /// Монеты без пары со статусом 1 (для журнала).
    pub missing: Vec<String>,
    /// Число записей подписки, где Bitget подтвердил Reality. Classic их не обслуживает.
    pub reality: usize,
    /// Монеты, которыми можно торговать через API хотя бы в одну сторону (онлайн и разрешена ключу в одну из сторон).
    pub tickers: Vec<String>,
    /// Состояние пары каждой монеты, у которой пара есть в справочнике.
    pub pairs: Vec<SpotPairState>,
}

impl Snapshot {
    /// Строит снимок по справочнику пар. Принимает: справочник, монеты подписки. Ошибок нет: монета без пары
    /// попадает в missing и в pairs не входит.
    pub fn build(symbols: &Symbols, assets: &[Asset]) -> Option<(Self, DateTime<Utc>)> {
        let (catalog, at) = symbols.dated_catalog()?;
        Some((Self::at(&catalog, assets, std::time::Instant::now()), at))
    }

    pub(super) fn at(
        catalog: &super::classic_catalog::Catalog,
        assets: &[Asset],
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
            let Some(rules) = catalog.rule(&a.ticker, now) else {
                if catalog.reality.contains(&a.ticker) {
                    s.reality += 1;
                } else if let Some(state) = catalog.state(&a.ticker, now) {
                    s.pairs.push(state);
                } else {
                    s.missing.push(a.ticker.clone());
                }
                continue;
            };
            let p = rules.state(&a.ticker);
            if p.online {
                s.books.push((a.clone(), rules.symbol.clone()));
                if p.api_buy || p.api_sell {
                    s.tickers.push(a.ticker.clone());
                }
            } else {
                s.missing.push(a.ticker.clone());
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
            .map(|p| p.ticker.clone())
            .collect()
    }

    /// Чем этот снимок отличается от прежнего — строки «ТИКЕР: было → стало» (для журнала). Ошибок нет.
    pub fn changes(&self, old: &Snapshot) -> Vec<String> {
        let find = |s: &Snapshot, t: &str| s.pairs.iter().find(|p| p.ticker == t).cloned();
        let mut tickers: Vec<&str> = self
            .pairs
            .iter()
            .chain(old.pairs.iter())
            .map(|p| p.ticker.as_str())
            .collect();
        tickers.sort();
        tickers.dedup();
        tickers
            .into_iter()
            .filter_map(|t| {
                let (a, b) = (find(old, t), find(self, t));
                (a != b)
                    .then(|| format!("{t}: {} → {}", describe(a.as_ref()), describe(b.as_ref())))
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
