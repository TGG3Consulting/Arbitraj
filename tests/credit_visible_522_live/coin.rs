//! Файл: tests/credit_visible_522_live/coin.rs
//! Что делает: монета MCRT живого случая 12.12 (контракт BSC — журнал бота, dex.router_graph_back bsc_contract),
//! справочник «MCRT на htx» и карта счёта биржи (решение 416), сделка MCRT DEX bsc → htx, ждущая доли.
//! Кто вызывает: tests/credit_visible_522_live/mod.rs (реэкспорт), тесты решения 522.
//! От чего зависит: arb::core.

use alloy_primitives::{Address, address};
use arb::core::Core;
use arb::core::credit_fact::CreditFact;
use arb::core::deal::{Deal, Step};
use arb::core::registry::{CoinEntry, Presence};
use arb::core::types::{Asset, ChainId, Direction, VenueId};
use serde_json::json;

use super::d;

/// Контракт MCRT в BSC (журнал живого случая: dex.router_graph_back, bsc_contract).
pub const MCRT: Address = address!("4b8285ab433d8f69cb48d5ad62b415ed1a221e4f");

/// Монета MCRT ядра (сеть BSC, контракт).
pub fn mcrt() -> Asset {
    Asset {
        chain: Some(ChainId("bsc".into())),
        ticker: "MCRT".into(),
        contract: Some(MCRT),
    }
}

/// Справочник: MCRT есть на htx под тикером MCRT (как у бота); карта счёта биржи (решение 416).
pub fn index(core: &Core) {
    let htx = VenueId("htx".into());
    let p = Presence {
        venue: htx.clone(),
        ticker: "MCRT".into(),
        network: None,
        can_receive: true,
        can_send: true,
        can_buy: true,
        can_sell: true,
        excluded: vec![],
        info: None,
        via: None,
        more: vec![],
        base_off: vec![],
    };
    let c = CoinEntry {
        asset: mcrt(),
        presence: vec![p],
        block: None,
        problem: None,
        wait: None,
        cex_cex: None,
        cex_cex_off: vec![],
        cex_cex_deny: vec![],
    };
    *core.inner.tickers.write().unwrap() = arb::core::ticker_index::index_of(&[c]);
    arb::core::coin_account::remember(&htx, &ChainId("bsc".into()), MCRT, "MCRT");
}

/// Сделка MCRT DEX bsc → htx, зачислена записью 37875.9717 (журнал 02:23:12.767), ждёт доли; снимка посторонних нет
/// (как у живой сделки: доля была «по факту» пылью).
pub fn deal(id: &str) -> Deal {
    let dir = Direction {
        asset: mcrt(),
        buy_on: VenueId("bsc_dex".into()),
        sell_on: VenueId("htx".into()),
        buy_cash: arb::core::types::Cash::Base,
        sell_cash: arb::core::types::Cash::Base,
    };
    let record = d("37875.9717");
    let mut x = Deal::new(id.into(), dir, json!({}), d("0"));
    x.step = Step::Selling;
    x.at = VenueId("htx".into());
    x.qty = record;
    x.invested = d("1.58");
    x.credit = Some(Box::new(CreditFact {
        venue: VenueId("htx".into()),
        record,
        outsider: None,
        outsider_at: None,
        share: None,
        basis: None,
        at: chrono::Utc::now(),
        rest: None,
        reread: None,
    }));
    x
}
