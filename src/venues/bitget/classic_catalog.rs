//! Класс продукта Bitget на один снимок V2/V3. Пропуск метки сохраняет у известной
//! пары только остаток срока исходного подтверждения. Отдельные часы отвечают за TTL и журнал.
//! Решение 770: каталог — на одну валюту пар, Catalogs — все нужные валюты одного снимка: пара ищется по монете и валюте.

use super::symbols::SymbolRules;
use crate::core::types::{Cash, Pair};
use crate::gateway::events::SpotPairState;
use chrono::{DateTime, Utc};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[derive(Clone, Copy)]
pub(super) struct Stamp {
    pub instant: Instant,
    pub utc: DateTime<Utc>,
}

impl Stamp {
    pub fn now() -> Self {
        Self {
            instant: Instant::now(),
            utc: Utc::now(),
        }
    }
}

#[derive(Clone, Copy)]
struct Previous {
    confirmed: Stamp,
    until: Instant,
}

pub(super) struct Missing {
    pub rules: SymbolRules,
    omitted: bool,
    previous: Option<Previous>,
}

impl Missing {
    pub fn new(rules: SymbolRules, omitted: bool) -> Self {
        Self {
            rules,
            omitted,
            previous: None,
        }
    }

    pub fn reason(&self) -> String {
        if let Some(previous) = self.previous {
            format!(
                "Bitget не подтвердил класс пары {}. Последнее подтверждение Classic: {}",
                self.rules.symbol, previous.confirmed.utc
            )
        } else {
            format!("Bitget не подтвердил класс пары {}", self.rules.symbol)
        }
    }
}

#[derive(Default)]
pub(super) struct Catalog {
    pub classic: Arc<HashMap<String, SymbolRules>>,
    pub reality: HashSet<String>,
    pub missing_class: HashMap<String, Missing>,
}

impl Catalog {
    /// Следующий снимок наследует первоначальное подтверждение только при точном совпадении V2.
    pub fn retain_known(&mut self, old: &Self, old_stamp: Stamp, limit: Option<Duration>) {
        let Some(limit) = limit else { return };
        for (ticker, unknown) in &mut self.missing_class {
            if !unknown.omitted {
                continue;
            }
            let prior = old
                .classic
                .get(ticker)
                .map(|rules| (rules, old_stamp, None))
                .or_else(|| {
                    let previous = old.missing_class.get(ticker)?;
                    let seen = previous.previous?;
                    Some((&previous.rules, seen.confirmed, Some(seen.until)))
                });
            let Some((rules, confirmed, previous_deadline)) = prior else {
                continue;
            };
            if (rules.symbol.as_str(), rules.quote.as_str())
                != (unknown.rules.symbol.as_str(), unknown.rules.quote.as_str())
            {
                continue;
            }
            if let Some(until) = confirmed.instant.checked_add(limit) {
                unknown.previous = Some(Previous {
                    confirmed,
                    until: previous_deadline.map_or(until, |d| d.min(until)),
                });
            }
        }
    }

    pub fn rule(&self, ticker: &str, now: Instant) -> Option<&SymbolRules> {
        self.classic.get(ticker).or_else(|| {
            let unknown = self.missing_class.get(ticker)?;
            (now < unknown.previous?.until).then_some(&unknown.rules)
        })
    }

    pub fn state(&self, on: &Pair, now: Instant) -> Option<SpotPairState> {
        if let Some(rules) = self.rule(&on.ticker, now) {
            return Some(rules.state(on));
        }
        let unknown = self.missing_class.get(&on.ticker)?;
        let mut state = unknown.rules.state(on);
        state.order_block = Some(unknown.reason());
        Some(state)
    }

    pub fn expiry(&self, now: Instant) -> Option<Instant> {
        self.missing_class
            .values()
            .filter_map(|u| u.previous.map(|p| p.until))
            .filter(|d| *d > now)
            .min()
    }
}

/// Каталоги всех нужных валют одного снимка V2/V3 (решение 770). Основная — первой.
#[derive(Default)]
pub(super) struct Catalogs(pub Vec<(Cash, Catalog)>);

/// Каталог одной валюты — основной (тесты, загрузка без списка валют).
impl From<Catalog> for Catalogs {
    fn from(one: Catalog) -> Self {
        Self(vec![(Cash::Base, one)])
    }
}

impl Catalogs {
    /// Каталог валюты. None — валюты в снимке нет. Ошибок нет.
    pub fn of(&self, cash: &Cash) -> Option<&Catalog> {
        self.0.iter().find(|(c, _)| c == cash).map(|(_, x)| x)
    }

    /// Как Catalog::retain_known — у каждой валюты со своим прежним каталогом. Ошибок нет.
    pub fn retain_known(&mut self, old: &Self, old_stamp: Stamp, limit: Option<Duration>) {
        for (cash, one) in &mut self.0 {
            if let Some(had) = old.of(cash) {
                one.retain_known(had, old_stamp, limit);
            }
        }
    }

    /// Правила пары, которой сейчас разрешён Classic. Ошибок нет.
    pub fn rule(&self, ticker: &str, cash: &Cash, now: Instant) -> Option<&SymbolRules> {
        self.of(cash)?.rule(ticker, now)
    }

    /// Состояние пары для ядра. None — пары нет. Ошибок нет.
    pub fn state(&self, on: &Pair, now: Instant) -> Option<SpotPairState> {
        self.of(on.cash())?.state(on, now)
    }

    /// Пара относится к Reality (нужен UTA). Ошибок нет.
    pub fn reality(&self, ticker: &str, cash: &Cash) -> bool {
        self.of(cash).is_some_and(|c| c.reality.contains(ticker))
    }

    /// Разрешён ли паре стакан Classic под этим символом. Ошибок нет.
    pub fn has_book(&self, on: &Pair, symbol: &str, now: Instant) -> bool {
        self.rule(&on.ticker, on.cash(), now)
            .is_some_and(|r| r.tradable() && r.symbol == symbol)
    }

    /// Ближайший конец срока неразмеченной пары любой валюты. Ошибок нет.
    pub fn expiry(&self, now: Instant) -> Option<Instant> {
        self.0.iter().filter_map(|(_, c)| c.expiry(now)).min()
    }
}
