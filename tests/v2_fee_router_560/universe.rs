//! Файл: tests/v2_fee_router_560/universe.rs
//! Что делает: перенос решения 560 в линию 1218 (Т3, решение владельца 18.12.2026: 560 действует и в реестре вселенной
//! DEX ↔ DEX) — книга найденных комиссий у реестра вселенной (Registry::universe с peer рынка, решение 572) своя: пул
//! peer читается с уже наложенной комиссией рынка, доказательство на пуле peer во вселенной не пишется (Set::Gone —
//! пула нет в своём реестре), retain вселенной книгу и запись рынка не трогает; свой пул вселенной — своя книга, рынок
//! не меняется. Записи пулов и комиссии — из записи узла (tests/data/v2_fee_router_2026-12-16).
//! Кто вызывает: tests/v2_fee_router_560/mod.rs (mod universe).
//! От чего зависит: arb::venues::bsc_dex::pools::{registry, registry_peer, v2_router_fee, v2_router_fee_reg},
//! tests/v2_fee_router_560 (запись). Моков нет.

use arb::core::types::PoolRef;
use arb::venues::bsc_dex::pools::registry::Registry;
use arb::venues::bsc_dex::pools::v2_router_fee::Found;
use arb::venues::bsc_dex::pools::v2_router_fee_reg::Set;

use super::{entry, fee, fixture};

/// Комиссия записи реестра (у вселенной — и записи peer). Ошибок нет (паника — пула нет).
fn fee_of(reg: &Registry, r: &PoolRef) -> Option<u32> {
    reg.get(r).unwrap().pool.fee_pips
}

#[test]
fn universe_has_own_book_and_retain_keeps_market_book() {
    let f = fixture();
    let found = Found {
        pips: fee(&f.pairs[1]),
        block: f.block,
    };
    let market = Registry::default();
    let e = entry(&f.pairs[1], "v2_fork", f.block);
    let r = e.pool.reference.clone();
    market.put(e);
    market.set_router_fee(&r, found);
    let uni = Registry::universe("bsc_dex", Some(market.clone()));
    // Пул рынка через peer — запись с наложенной комиссией рынка; книга вселенной пуста.
    assert_eq!(fee_of(&uni, &r), Some(found.pips));
    assert_eq!(uni.router_fee(&r), None);
    // Доказательство на пуле peer во вселенной не пишется: пула нет в своём реестре.
    assert_eq!(uni.set_router_fee(&r, found).0, Set::Gone);
    assert_eq!(uni.router_fee(&r), None);
    // retain вселенной не трогает книгу и запись рынка.
    uni.retain(|_| false);
    assert_eq!(market.router_fee(&r), Some(found));
    assert_eq!(fee_of(&market, &r), Some(found.pips));
    // Свой пул вселенной — своя книга; у рынка этого пула в книге нет.
    let own = entry(&f.pairs[0], "v2_fork", f.block);
    let r0 = own.pool.reference.clone();
    uni.put(own);
    let zero = Found {
        pips: fee(&f.pairs[0]),
        block: f.block,
    };
    assert_eq!(uni.set_router_fee(&r0, zero).0, Set::Written { was: None });
    assert_eq!(
        (uni.router_fee(&r0), market.router_fee(&r0)),
        (Some(zero), None)
    );
    uni.retain(|_| false);
    assert_eq!(uni.router_fee(&r0), None);
    assert_eq!(market.router_fee(&r), Some(found));
}
