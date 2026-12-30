//! Файл: replay/raw_bingx.rs
//! Что делает: строки журнала BingX → входы ядра тем же кодом адаптера (без сети):
//! - «rest /openApi/spot/v1/common/symbols» → venues/bingx/symbols.rs parse_list + Symbols::load → pairs.rs
//!   Snapshot::build(...).event (SpotPairs, loaded_at = t строки);
//! - «rest /openApi/wallets/v1/capital/config/getall» → venues/bingx/wallet.rs parse_networks (свои сети — только
//!   venue.bsc_network: сеть по умолчанию, как core/net_chain.rs для BSC);
//! - «rest /openApi/spot/v1/user/commissionRate» → ставка тейкера (поле takerCommissionRate, как fees.rs fetch);
//! - кадры WS (уже после GZIP — ws_conn.rs:121-132) → venues/bingx/depth.rs parse → стакан.
//!
//! Монеты подписки (assets) — монеты справочника сетей с адресом в BSC (core/subscribe.rs: «бирже — все её монеты с
//! сетью BSC и адресом контракта»); добавочные стаканы (BNB, venue.price_assets) не нужны фильтру и сигналу.
//! Кто вызывает: replay/raw_venue.rs.
//! От чего зависит: venues/bingx (symbols, pairs, wallet, depth, num), settings.
//! Настройки: venue.quote_asset, venue.bsc_network (по бирже).

use std::collections::HashMap;

use crate::core::types::{Asset, VenueId};
use crate::settings::read::At;
use crate::settings::store::Store;
use crate::venues::bingx::{depth, num, pairs::Snapshot, symbols, wallet};

use super::raw_read::RawLine;
use super::raw_venue::{Decoded, at, book, rest_data, rest_path};

const ID: &str = "bingx";

/// Справочники BingX между строками.
#[derive(Default)]
pub struct Bingx {
    symbols: symbols::Symbols,
    loaded: Option<i64>,
    /// Символ BingX → тикер.
    rev: HashMap<String, String>,
    /// Монеты подписки: тикер → монета (с адресом BSC).
    assets: HashMap<String, Asset>,
}

impl Bingx {
    /// Что делает: разбор строки. Принимает: строку, настройки. Возвращает: входы. Ошибок нет.
    pub fn decode(&mut self, l: &RawLine, s: &Store) -> Vec<Decoded> {
        let at_v = At {
            venue: Some(ID),
            coin: None,
        };
        match rest_path(&l.conn) {
            Some("/openApi/spot/v1/common/symbols") => {
                let Some(data) = rest_data(&l.msg) else {
                    return vec![Decoded::Skip];
                };
                let Ok(quote) = crate::settings::venue_quotes::base(s, at_v) else {
                    return vec![Decoded::NoInput(
                        "bingx: venue.quote_asset не задана — справочник пар не разобран".into(),
                    )];
                };
                match symbols::parse_list(&data, &quote) {
                    Ok(map) => {
                        self.rev = map
                            .iter()
                            .map(|(t, r)| (r.symbol.clone(), t.clone()))
                            .collect();
                        self.symbols.load(map, at(l.t));
                        self.loaded = Some(l.t);
                        vec![self.pairs()]
                    }
                    Err(e) => vec![Decoded::NoInput(format!("bingx symbols: {}", e.message))],
                }
            }
            Some("/openApi/wallets/v1/capital/config/getall") => {
                let Some(data) = rest_data(&l.msg) else {
                    return vec![Decoded::Skip];
                };
                let Ok(bsc) = s.text("venue.bsc_network", at_v) else {
                    return vec![Decoded::NoInput(
                        "bingx: venue.bsc_network не задана — сети не разобраны".into(),
                    )];
                };
                match wallet::parse_networks(&data, &bsc, &VenueId(ID.into())) {
                    Ok(list) => {
                        for i in list.iter().filter(|i| i.asset.contract.is_some()) {
                            self.assets.insert(i.asset.ticker.clone(), i.asset.clone());
                        }
                        let mut out = vec![Decoded::Networks(list)];
                        if self.loaded.is_some() {
                            out.push(self.pairs());
                        }
                        out
                    }
                    Err(e) => vec![Decoded::NoInput(format!(
                        "bingx config/getall: {}",
                        e.message
                    ))],
                }
            }
            Some("/openApi/spot/v1/user/commissionRate") => match rest_data(&l.msg) {
                Some(d) => num::dec(&d, "takerCommissionRate")
                    .map_or(vec![Decoded::Skip], |r| vec![Decoded::Fee(r)]),
                None => vec![Decoded::Skip],
            },
            Some(_) => vec![Decoded::Skip],
            None => self.ws(l),
        }
    }

    /// Что делает: событие SpotPairs по монетам подписки (по тикеру — порядок устойчивый). Ошибок нет.
    fn pairs(&self) -> Decoded {
        let mut assets: Vec<Asset> = self.assets.values().cloned().collect();
        assets.sort_by(|a, b| a.ticker.cmp(&b.ticker));
        let snap = Snapshot::build(&self.symbols, &assets);
        Decoded::Pairs(Box::new(
            snap.event(VenueId(ID.into()), at(self.loaded.unwrap_or_default())),
        ))
    }

    /// Что делает: кадр WS → стакан. Принимает: строку. Возвращает: стакан, пометку или пропуск. Ошибок нет.
    fn ws(&self, l: &RawLine) -> Vec<Decoded> {
        match depth::parse(&l.msg) {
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
            depth::Msg::BadDepth { symbol, reason } => {
                vec![Decoded::NoInput(format!(
                    "bingx: стакан {symbol} не разобран: {reason}"
                ))]
            }
            _ => vec![Decoded::Skip],
        }
    }
}
