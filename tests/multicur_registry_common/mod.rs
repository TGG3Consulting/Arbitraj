//! Файл: tests/multicur_registry_common/mod.rs
//! Что делает: решение 770, П3.1 — входы справочника монет: записанные справочники сетей BingX
//! (tests/data/bingx_2026-10-24/config_getall.json) и Gate (tests/data/cex_samples_2026_11_04/gate_spot_currencies.json); состояния пар и
//! стаканы СОСТАВЛЕНЫ — по кругу все причины отсева пары, чтобы каждая ветка core/presence.rs встретилась у сотен монет.
//! Кто вызывает: tests/multicur_registry_single_770.rs, tests/multicur_registry_770.rs. От чего зависит: arb::core, arb::venues::{bingx, gate}.
#![allow(dead_code)]

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

use arb::core::market_state::MarketState;
use arb::core::registry_build::Networks;
use arb::core::types::{Asset, Cash, CoinNetworkInfo, OrderBook, VenueId};
use arb::gateway::events::{MarketEvent, SpotPairState};
use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde_json::Value;

pub fn v(s: &str) -> VenueId {
    VenueId(s.into())
}

pub fn at() -> DateTime<Utc> {
    DateTime::from_timestamp_millis(1_792_868_538_956).unwrap()
}

fn json_file(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

/// Записанные сети BingX и Gate; время получения — одно, чтобы снимок не менялся.
pub fn networks() -> Networks {
    let gate = arb::venues::gate::networks_parse::parse_networks(
        &json_file("tests/data/cex_samples_2026_11_04/gate_spot_currencies.json"),
        &Value::Array(vec![]),
        "BSC",
        &v("gate"),
        false,
        &HashMap::new(),
        &|_| Some(2),
    );
    let raw = json_file("tests/data/bingx_2026-10-24/config_getall.json");
    let bingx = arb::venues::bingx::wallet::parse_networks(&raw["data"], "BEP20", &v("bingx"));
    let fixed = |mut l: Vec<CoinNetworkInfo>| {
        l.iter_mut().for_each(|i| i.updated_at = at());
        Arc::new(l)
    };
    HashMap::from([(v("bingx"), fixed(bingx.unwrap())), (v("gate"), fixed(gate.unwrap().list))])
}

/// Тикеры биржи по алфавиту.
pub fn tickers(nets: &Networks, venue: &str) -> Vec<String> {
    let all: BTreeSet<String> = nets[&v(venue)].iter().map(|i| i.asset.ticker.clone()).collect();
    all.into_iter().collect()
}

/// Открытая пара.
pub fn pair(ticker: &str, cash: Cash) -> SpotPairState {
    SpotPairState {
        ticker: ticker.into(),
        status: 1,
        online: true,
        api_buy: true,
        api_sell: true,
        step_size: Decimal::ONE,
        min_notional: None,
        max_notional: None,
        min_qty: None,
        max_qty: None,
        order_block: None,
        price_band: None,
        cash,
    }
}

/// Событие пар так, как его составляет адаптер: `tickers` — монеты с торгуемой парой к основной валюте.
pub fn pairs_event_at(venue: &str, pairs: Vec<SpotPairState>, cut: Vec<(String, Cash, String)>, loaded_at: DateTime<Utc>) -> MarketEvent {
    let good = |p: &&SpotPairState| p.cash.is_base() && p.online && (p.api_buy || p.api_sell) && p.order_block.is_none();
    let tickers = pairs.iter().filter(good).map(|p| p.ticker.clone()).collect();
    MarketEvent::SpotPairs { venue: v(venue), tickers, pairs, loaded_at, cut }
}

/// То же, справочник пар получен во время записи.
pub fn pairs_event(venue: &str, pairs: Vec<SpotPairState>, cut: Vec<(String, Cash, String)>) -> MarketEvent {
    pairs_event_at(venue, pairs, cut, at())
}

/// Стакан пришёл (уровни справочнику не нужны).
pub fn book_event(venue: &str, ticker: &str, cash: Cash) -> MarketEvent {
    MarketEvent::Book(OrderBook {
        venue: v(venue),
        asset: Asset { chain: None, ticker: ticker.into(), contract: None },
        bids: vec![],
        asks: vec![],
        exchange_time: None,
        received_at: at(),
        cash,
    })
}

/// Рынок одной валюты: пары и стаканы по кругу — нет пары, не торгуется, нет API, тип ордера, только покупка, только продажа, открыта;
/// у каждой пятой открытой нет стакана.
pub fn market(nets: &Networks) -> MarketState {
    let mut m = MarketState::default();
    for venue in ["bingx", "gate"] {
        let mut pairs = vec![];
        for (i, t) in tickers(nets, venue).iter().enumerate() {
            let mut p = pair(t, Cash::Base);
            match i % 11 {
                0 => continue,
                1 => (p.online, p.status) = (false, 5),
                2 => (p.api_buy, p.api_sell) = (false, false),
                3 => p.order_block = Some("нет LIMIT".into()),
                4 => p.api_sell = false,
                5 => p.api_buy = false,
                _ => {}
            }
            pairs.push(p);
            if i % 5 != 0 {
                m.apply(book_event(venue, t, Cash::Base));
            }
        }
        m.apply(pairs_event(venue, pairs, vec![]));
    }
    m
}
