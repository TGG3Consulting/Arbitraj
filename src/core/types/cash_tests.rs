//! Проверки решения 770, П0.1 (cash.rs, px.rs): старая запись равна новой основной валюты; одна валюта не меняет ни JSON,
//! ни тексты; чужая валюта читается обратно. Строки JSON — вид прежней сборки.
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

use alloy_primitives::address;
use rust_decimal::Decimal;

use super::*;
use crate::core::types::{
    Direction, OrderBook, OwnPx, Quote, RawQuote, Side, TradeRequest, UnitPx, VenueId,
};
use crate::gateway::pending::PendingRef;

const ASSET: &str =
    r#"{"ticker":"CAKE","bsc_contract":"0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82"}"#;

/// Направление записи прежней сборки (без валют).
fn old_json() -> String {
    format!(r#"{{"asset":{ASSET},"buy_on":"mexc","sell_on":"bsc_dex"}}"#)
}

/// То же направление, собранное в коде.
fn direction(buy_cash: Cash, sell_cash: Cash) -> Direction {
    Direction {
        asset: serde_json::from_str(ASSET).unwrap(),
        buy_on: VenueId("mexc".into()),
        sell_on: VenueId("bsc_dex".into()),
        buy_cash,
        sell_cash,
    }
}

fn hash(d: &Direction) -> u64 {
    let mut h = DefaultHasher::new();
    d.hash(&mut h);
    h.finish()
}

fn text<T: serde::Serialize>(v: &T) -> String {
    serde_json::to_string(v).unwrap()
}

fn usdc() -> Cash {
    Cash::Named("USDC".into())
}

#[test]
fn old_direction_equals_base_and_hashes_same() {
    let old: Direction = serde_json::from_str(&old_json()).unwrap();
    let new = direction(Cash::Base, Cash::Base);
    assert_eq!(old, new);
    assert_eq!(hash(&old), hash(&new));
    let other = direction(usdc(), Cash::Base);
    assert_ne!(old, other, "другая валюта покупки — другое направление");
    assert_ne!(hash(&old), hash(&other));
    assert_ne!(old, direction(Cash::Base, usdc()));
}

#[test]
fn base_is_not_written() {
    assert_eq!(text(&direction(Cash::Base, Cash::Base)), old_json());
    let request = format!(
        r#"{{"venue":"mexc","asset":{ASSET},"side":"Buy","qty":"10","worst_price":"1.50","deal_id":"d","route":null,"exit_position":false,"remeasure":null}}"#
    );
    let r: TradeRequest = serde_json::from_str(&request).unwrap();
    assert_eq!((&r.cash, &r.client_id), (&Cash::Base, &None));
    assert_eq!(r.worst_price.get(), Decimal::new(150, 2));
    assert_eq!(text(&r), request);
    let quote = format!(
        r#"{{"venue":"mexc","asset":{ASSET},"side":"Sell","qty":"10","fillable_qty":"9","avg_price":"1.5","costs":[],"route":null,"signal_route":null,"pick":null,"at":"2026-12-28T00:00:00Z"}}"#
    );
    let q: Quote = serde_json::from_str(&quote).unwrap();
    assert!(q.cash.is_base() && q.raw.is_none());
    assert_eq!(text(&q), quote);
    let book = format!(
        r#"{{"venue":"mexc","asset":{ASSET},"bids":[{{"price":"1","qty":"2"}}],"asks":[],"exchange_time":null,"received_at":"2026-12-28T00:00:00Z"}}"#
    );
    let b: OrderBook = serde_json::from_str(&book).unwrap();
    assert_eq!(text(&b), book);
    let pending = PendingRef::order("CAKE-USDT", "own-1", Decimal::ONE, &crate::core::types::Cash::Base);
    assert_eq!(text(&pending), r#"{"symbol":"CAKE-USDT","client_id":"own-1","sent_qty":"1"}"#);
}

#[test]
fn named_round_trip() {
    let usdt = address!("55d398326f99059fF775485246999027B3197955");
    let d = direction(usdc(), Cash::Token(Box::new(("USDT".into(), usdt))));
    let text = serde_json::to_string(&d).unwrap();
    assert!(text.contains(r#""buy_cash":"USDC","sell_cash":"USDT 0x55d398326f99059fF775485246999027B3197955""#), "{text}");
    assert_eq!(serde_json::from_str::<Direction>(&text).unwrap(), d);
    let raw = RawQuote { cash: usdc(), avg_price: Decimal::new(101, 2), cur: String::new(), costs: vec![], unit: None, why: None, home: None };
    let text = serde_json::to_string(&raw).unwrap();
    assert_eq!(text, r#"{"cash":"USDC","avg_price":"1.01"}"#);
    assert_eq!(serde_json::from_str::<RawQuote>(&text).unwrap(), raw);
    assert!(serde_json::from_str::<Cash>(r#""""#).is_err(), "пустая валюта — ошибка записи");
    assert!(serde_json::from_str::<Cash>(r#""USDC 0xzz""#).is_err(), "адрес не читается");
}

#[test]
fn debug_hides_base() {
    let d = direction(Cash::Base, Cash::Base);
    let a = format!("{:?}", d.asset);
    assert_eq!(
        format!("{d:?}"),
        format!(r#"Direction {{ asset: {a}, buy_on: VenueId("mexc"), sell_on: VenueId("bsc_dex") }}"#)
    );
    let named = format!("{:?}", direction(usdc(), Cash::Base));
    assert!(named.contains(r#"buy_cash: Named("USDC")"#) && !named.contains("sell_cash"), "{named}");
    assert_eq!(
        format!("{:?}", PendingRef::withdraw("w-1")),
        r#"PendingRef { symbol: None, client_id: Some("w-1"), cash_action: None, venue_ref: None, sent_qty: None, sent_at_s: None, received: None, nonce: None, parse: None }"#
    );
    assert_eq!(format!("{:?}", Pair::for_test(&d.asset, Cash::Base)), a);
}

/// Направление лежит по значению в картах и задачах: редкий вариант Token не должен его раздувать.
#[test]
fn cash_stays_small() {
    assert!(size_of::<Cash>() <= 3 * size_of::<usize>(), "{}", size_of::<Cash>());
}

#[test]
fn pair_reads_as_its_asset() {
    let d = direction(Cash::Base, Cash::Base);
    let p = Pair::for_test(&d.asset, usdc());
    assert_eq!((p.ticker.as_str(), p.asset(), p.cash()), ("CAKE", &d.asset, &usdc()));
    assert_ne!(p, Pair::for_test(&d.asset, Cash::Base), "две валюты — две пары");
}

#[test]
fn prices_look_like_numbers() {
    let v = Decimal::new(10100, 4);
    let (own, unit) = (OwnPx::for_test(v), UnitPx::for_test(v));
    assert_eq!((format!("{own}"), format!("{own:?}")), (format!("{v}"), format!("{v:?}")));
    assert_eq!((format!("{unit}"), format!("{unit:?}")), (format!("{v}"), format!("{v:?}")));
    assert_eq!(serde_json::to_string(&own).unwrap(), serde_json::to_string(&v).unwrap());
    assert_eq!(serde_json::to_string(&unit).unwrap(), serde_json::to_string(&v).unwrap());
}

#[test]
fn one_currency_books_match_the_core_walk() {
    use crate::core::types::{OwnBook, UnitBook};
    let book: OrderBook = serde_json::from_str(&format!(
        r#"{{"venue":"mexc","asset":{ASSET},"bids":[{{"price":"3","qty":"2"}},{{"price":"2","qty":"5"}}],"asks":[],"exchange_time":null,"received_at":"2026-12-28T00:00:00Z"}}"#
    ))
    .unwrap();
    let (own, unit) = (OwnBook::new(&book), UnitBook::same(&book));
    let four = Decimal::from(4);
    let deepest = crate::gateway::frozen::deepest(&book, Side::Sell, four);
    assert_eq!(deepest, Some(Decimal::TWO));
    assert_eq!(own.deepest(Side::Sell, four).map(OwnPx::get), deepest);
    assert_eq!(unit.deepest(Side::Sell, four).map(UnitPx::get), deepest);
    assert_eq!(own.walk(Side::Sell, four), (four, Decimal::TEN));
    assert_eq!(unit.walk(Side::Sell, four), (four, Decimal::TEN));
    assert_eq!(own.best(Side::Sell).map(OwnPx::get), Some(Decimal::from(3)));
    assert_eq!(unit.best(Side::Buy), None);
    assert_eq!(own.levels(Side::Sell).count(), unit.levels(Side::Sell).count());
}
