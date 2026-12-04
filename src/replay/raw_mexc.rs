//! Файл: replay/raw_mexc.rs
//! Что делает: строки журнала MEXC → входы ядра тем же кодом адаптера (без сети):
//! - «rest /api/v3/exchangeInfo» + «rest /api/v3/selfSymbols» → venues/mexc/symbols_parse.rs self_symbols, parse_list +
//!   Symbols::load (как symbols.rs refresh: справочник ставится после обоих ответов; loaded_at — t последнего из двух)
//!   → pairs.rs Snapshot::build(..., venue.order_type).event (SpotPairs);
//! - «rest /api/v3/capital/config/getall» → venues/mexc/networks_parse.rs parse_networks (свои сети — только
//!   venue.bsc_network; min_ok — venue.deposit_min_absent_ok, как wallet.rs);
//! - «rest /api/v3/tradeFee» → ставка тейкера (data.takerCommission, как fees.rs fetch);
//! - кадры WS: текст — JSON, двоичные — hex (ws_conn.rs:159-160, при raw.book_frames = да) → depth.rs parse_text /
//!   parse_binary; частичный стакан — стакан; кадр изменений (решение 420) — «нет входа»: снимок /api/v3/depth в журнале без символа.
//! Кто вызывает: replay/raw_venue.rs.
//! От чего зависит: venues/mexc (symbols, symbols_parse, networks_parse, pairs, depth, num), hex, settings.
//! Настройки: venue.quote_asset, venue.bsc_network, venue.order_type, venue.deposit_min_absent_ok (по бирже).

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::core::types::{Asset, VenueId};
use crate::settings::read::At;
use crate::settings::store::Store;
use crate::venues::mexc::{depth, networks_parse, num, pairs::Snapshot, symbols, symbols_parse};

use super::raw_read::RawLine;
use super::raw_venue::{Decoded, at, book, rest_data, rest_path};

const ID: &str = "mexc";

/// Справочники MEXC между строками.
#[derive(Default)]
pub struct Mexc {
    symbols: symbols::Symbols,
    info: Option<(i64, Value)>,
    allowed: Option<(i64, HashSet<String>)>,
    loaded: Option<i64>,
    rev: HashMap<String, String>,
    assets: HashMap<String, Asset>,
}

impl Mexc {
    /// Что делает: разбор строки. Принимает: строку, настройки. Возвращает: входы. Ошибок нет.
    pub fn decode(&mut self, l: &RawLine, s: &Store) -> Vec<Decoded> {
        let at_v = At {
            venue: Some(ID),
            coin: None,
        };
        match rest_path(&l.conn) {
            Some("/api/v3/exchangeInfo") => {
                let Some(d) = rest_data(&l.msg) else {
                    return vec![Decoded::Skip];
                };
                self.info = Some((l.t, d));
                self.load(s)
            }
            Some("/api/v3/selfSymbols") => {
                let Some(d) = rest_data(&l.msg) else {
                    return vec![Decoded::Skip];
                };
                match symbols_parse::self_symbols(&d) {
                    Ok(set) => self.allowed = Some((l.t, set)),
                    Err(e) => {
                        return vec![Decoded::NoInput(format!("mexc selfSymbols: {}", e.message))];
                    }
                }
                self.load(s)
            }
            Some("/api/v3/capital/config/getall") => {
                let Some(d) = rest_data(&l.msg) else {
                    return vec![Decoded::Skip];
                };
                let Ok(bsc) = s.text("venue.bsc_network", at_v) else {
                    return vec![Decoded::NoInput(
                        "mexc: venue.bsc_network не задана — сети не разобраны".into(),
                    )];
                };
                let min_ok = s.flag("venue.deposit_min_absent_ok", at_v).unwrap_or(false);
                match networks_parse::parse_networks(
                    &d,
                    &bsc,
                    &VenueId(ID.into()),
                    min_ok,
                    &self.symbols,
                ) {
                    Ok(p) => {
                        for i in p.list.iter().filter(|i| i.asset.contract.is_some()) {
                            self.assets.insert(i.asset.ticker.clone(), i.asset.clone());
                        }
                        let mut out = vec![Decoded::Networks(p.list)];
                        if self.loaded.is_some() {
                            out.push(self.pairs(s));
                        }
                        out
                    }
                    Err(e) => vec![Decoded::NoInput(format!(
                        "mexc config/getall: {}",
                        e.message
                    ))],
                }
            }
            Some("/api/v3/tradeFee") => match rest_data(&l.msg) {
                Some(d) => num::dec(&d, "takerCommission")
                    .map_or(vec![Decoded::Skip], |r| vec![Decoded::Fee(r)]),
                None => vec![Decoded::Skip],
            },
            Some(_) => vec![Decoded::Skip],
            None => self.ws(l),
        }
    }

    /// Что делает: ставит справочник пар, когда есть оба ответа. Принимает: настройки. Возвращает: SpotPairs или
    /// пометку. Ошибок нет.
    fn load(&mut self, s: &Store) -> Vec<Decoded> {
        let (Some((ti, info)), Some((ta, allowed))) = (&self.info, &self.allowed) else {
            return vec![Decoded::Skip];
        };
        let t = (*ti).max(*ta);
        let Ok(quote) = s.text(
            "venue.quote_asset",
            At {
                venue: Some(ID),
                coin: None,
            },
        ) else {
            return vec![Decoded::NoInput(
                "mexc: venue.quote_asset не задана — справочник пар не разобран".into(),
            )];
        };
        let parsed = symbols_parse::parse_list(info, &quote, allowed);
        match parsed {
            Ok(map) => {
                self.rev = map
                    .iter()
                    .map(|(tk, r)| (r.symbol.clone(), tk.clone()))
                    .collect();
                self.symbols.load(map, at(t));
                self.loaded = Some(t);
                vec![self.pairs(s)]
            }
            Err(e) => vec![Decoded::NoInput(format!(
                "mexc exchangeInfo: {}",
                e.message
            ))],
        }
    }

    /// Что делает: SpotPairs по монетам подписки (venue.order_type — как market.rs). Ошибок нет.
    fn pairs(&self, s: &Store) -> Decoded {
        let mut assets: Vec<Asset> = self.assets.values().cloned().collect();
        assets.sort_by(|a, b| a.ticker.cmp(&b.ticker));
        let ot = s
            .text(
                "venue.order_type",
                At {
                    venue: Some(ID),
                    coin: None,
                },
            )
            .ok();
        let snap = Snapshot::build(&self.symbols, &assets, ot.as_deref());
        Decoded::Pairs(snap.event(VenueId(ID.into()), at(self.loaded.unwrap_or_default())))
    }

    /// Что делает: кадр WS → стакан. Принимает: строку. Возвращает: стакан, пометку или пропуск. Ошибок нет.
    fn ws(&self, l: &RawLine) -> Vec<Decoded> {
        let msg = if l.msg.starts_with('{') {
            depth::parse_text(&l.msg)
        } else {
            match hex::decode(&l.msg) {
                Ok(b) => depth::parse_binary(&b),
                Err(_) => return vec![Decoded::Skip],
            }
        };
        match msg {
            depth::Msg::Depth {
                symbol,
                bids,
                asks,
                exchange_time,
            } => {
                vec![book(
                    ID,
                    &self.rev,
                    &self.assets,
                    symbol,
                    bids,
                    asks,
                    exchange_time,
                    l.t,
                )]
            }
            depth::Msg::Diff { symbol, .. } => vec![Decoded::NoInput(format!(
                "mexc: кадр изменений {symbol} — снимок /api/v3/depth в журнале без символа, стакан не собрать"
            ))],
            depth::Msg::Bad { reason, .. } => vec![Decoded::NoInput(format!(
                "mexc: кадр не разобран: {reason}"
            ))],
            _ => vec![Decoded::Skip],
        }
    }
}
