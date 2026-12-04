//! Файл: replay/raw_state.rs
//! Что делает: состояние прогона сырого журнала (рынок ядра, справочник сетей, вердикты фильтра, карта направлений) и
//! пересчёт фильтра на момент: строки «filter» по монетам со сменой вердикта (raw_filter.rs), направления биржа →
//! биржа по (биржа, тикер) для пересчёта сигнала на кадре стакана. Справочник сетей сливается по тикеру: путь REST
//! один у всего справочника и у справочника одной монеты (venues/bingx/wallet.rs:46-63) — их не различить.
//! Кто вызывает: replay/raw_run.rs.
//! От чего зависит: replay/raw_filter.rs, raw_eval.rs, raw_out.rs, raw_venue.rs, core (market_state, registry_build).
//! Настройки: venue.enabled (биржи справочника) и что читает raw_filter.rs.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use serde_json::{Value, json};

use crate::core::market_state::MarketState;
use crate::core::registry_build::Networks;
use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::settings::store::Store;

use super::raw_eval::{Dir, Eval};
use super::raw_filter;
use super::raw_out::Out;
use super::raw_venue::Parser;

/// Состояние прогона.
pub struct Run {
    pub store: Store,
    pub parsers: BTreeMap<String, Parser>,
    pub market: MarketState,
    pub nets: Networks,
    pub verdicts: HashMap<String, Value>,
    /// (биржа, тикер) → направления монеты с этой биржей.
    pub dirs: HashMap<(String, String), Vec<Dir>>,
    pub eval: Eval,
    pub lines: u64,
}

impl Run {
    /// Что делает: сливает ответ справочника сетей по тикеру (путь один у всего справочника и у одной монеты).
    /// Принимает: биржу, записи ответа. Ошибок нет.
    pub fn merge_nets(&mut self, venue: &str, list: Vec<crate::core::types::CoinNetworkInfo>) {
        let v = VenueId(venue.to_string());
        let tickers: std::collections::HashSet<String> =
            list.iter().map(|i| i.asset.ticker.clone()).collect();
        let mut all: Vec<_> = self
            .nets
            .get(&v)
            .map(|a| {
                a.iter()
                    .filter(|i| !tickers.contains(&i.asset.ticker))
                    .cloned()
                    .collect()
            })
            .unwrap_or_default();
        all.extend(list);
        all.sort_by(|a, b| (&a.asset.ticker, &a.network).cmp(&(&b.asset.ticker, &b.network)));
        self.nets.insert(v, Arc::new(all));
    }

    /// Что делает: фильтр на момент t: строки «filter» по монетам со сменой вердикта, карта направлений.
    /// Принимает: t, писатель. Ошибки: запись.
    pub fn filter(&mut self, t: i64, out: &mut Out) -> Result<(), String> {
        let venues: Vec<VenueId> = self
            .parsers
            .keys()
            .filter(|v| {
                self.store
                    .flag(
                        "venue.enabled",
                        At {
                            venue: Some(v.as_str()),
                            coin: None,
                        },
                    )
                    .unwrap_or(false)
            })
            .map(|v| VenueId(v.clone()))
            .collect();
        let coins = raw_filter::coins(
            &self.store,
            &self.market,
            &self.nets,
            &venues,
            super::raw_venue::at(t),
        );
        let mut seen = std::collections::HashSet::new();
        self.dirs.clear();
        for c in &coins {
            let key = raw_filter::key(c);
            let v = raw_filter::verdict(c);
            seen.insert(key.clone());
            if self.verdicts.get(&key) != Some(&v) {
                let mut line = json!({ "k": "filter", "t": t });
                if let (Some(o), Value::Object(src)) = (line.as_object_mut(), &v) {
                    o.extend(src.clone());
                }
                out.line(line)?;
                self.verdicts.insert(key.clone(), v);
            }
            for d in c.directions() {
                let tk = |v: &VenueId| {
                    c.presence
                        .iter()
                        .find(|p| &p.venue == v)
                        .map(|p| p.ticker.clone())
                        .unwrap_or_default()
                };
                let dir = Dir {
                    id: format!("{key}|{}>{}", d.buy_on.0, d.sell_on.0),
                    ta: tk(&d.buy_on),
                    tb: tk(&d.sell_on),
                    dir: d,
                };
                for (v, tkr) in [(&dir.dir.buy_on, &dir.ta), (&dir.dir.sell_on, &dir.tb)] {
                    self.dirs
                        .entry((v.0.clone(), tkr.clone()))
                        .or_default()
                        .push(dir.clone());
                }
            }
        }
        let mut gone: Vec<String> = self
            .verdicts
            .keys()
            .filter(|k| !seen.contains(*k))
            .cloned()
            .collect();
        gone.sort();
        for k in gone {
            self.verdicts.remove(&k);
            out.line(json!({ "k": "filter", "t": t, "coin": k, "pass": false, "dirs": [], "why": ["нет в справочнике"] }))?;
        }
        Ok(())
    }
}
