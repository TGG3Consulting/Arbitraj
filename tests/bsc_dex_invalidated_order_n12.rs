//! TASKS (ревью 333/334, Н12 (1)): «пулы монеты недостоверны» (MarketEvent::Invalidated площадки DEX) при полном канале
//! ядра — в общий набор канала (Key::Coin, pools/invalidated.rs), по порядку с пулами: пул, ждавший раньше, уходит
//! до Invalidated, пул, отданный позже, — после (прежде — отдельной задачей `out.send`, порядок не держался).
//! Настоящий канал tokio ёмкости 1; события пулов — метки (как tests/gateway_book_events_keep_324.rs: порядок набора
//! от вида события не зависит). Монета — CAKE в BSC (адрес из записи tests/data/indexers_2026-10-24).
use std::str::FromStr;

use alloy_primitives::Address;
use arb::core::types::{PoolRef, VenueId};
use arb::gateway::core_out;
use arb::gateway::core_out_item::{Item, Key};
use arb::gateway::events::MarketEvent;
use arb::gateway::keep_last::Offer;
use tokio::sync::mpsc;

fn v() -> VenueId {
    VenueId("bsc_dex".into())
}

fn pool(n: u8) -> (Key, Item) {
    let key = Key::Pool(v(), PoolRef::Contract(Address::repeat_byte(n)));
    let ev = MarketEvent::Notice { venue: v(), code: "pool".into(), text: format!("P{n}") };
    (key, Item::Event(ev))
}

fn tag(ev: &MarketEvent) -> String {
    match ev {
        MarketEvent::Invalidated { ticker, .. } => format!("inv {ticker}"),
        MarketEvent::Notice { text, .. } => text.clone(),
        _ => "?".into(),
    }
}

#[tokio::test]
async fn invalidated_keeps_order_with_pools() {
    let cake = Address::from_str("0x0E09FaBB73Bd3Ade0a17ECC321fD13a19e81cE82").unwrap();
    let (tx, mut rx) = mpsc::channel::<MarketEvent>(1);
    let feed = core_out::of(&tx);
    let (k, i) = pool(1);
    assert_eq!(feed.offer(&tx, k, i, || true), Offer::Sent);
    let (k, i) = pool(2);
    assert_eq!(feed.offer(&tx, k, i, || true), Offer::Deferred { start: true });
    let inv = MarketEvent::Invalidated { venue: v(), ticker: "CAKE".into(), address: Some(cake), cash: arb::core::types::Cash::Base };
    // Как pools/invalidated.rs при Fast::Full/Busy: не теряется (Ask — да), не срочное — в конец набора.
    assert_eq!(feed.offer(&tx, Key::Coin(v(), cake), Item::Event(inv), || true), Offer::Deferred { start: false });
    let (k, i) = pool(3);
    assert_eq!(feed.offer(&tx, k, i, || true), Offer::Deferred { start: false });
    let mut got = vec![];
    for _ in 0..4 {
        got.push(tag(&rx.recv().await.unwrap()));
    }
    assert_eq!(got, ["P1", "P2", "inv CAKE", "P3"]);
}
