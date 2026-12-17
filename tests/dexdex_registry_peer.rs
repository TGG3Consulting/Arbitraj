//! Файл: tests/dexdex_registry_peer.rs
//! Что делает: решение 572 (этап 2б DEX ↔ DEX, К17 проекта; 4.1.4 «Общая память процесса») — retain реестра вселенной
//! не стирает общую память процесса (quote/prefetch_memo — вызовы прошлого чтения по (площадка, пул)) у пулов, которые
//! есть в рыночном реестре (peer), и стирает у своих пулов; retain рынка (peer = None) стирает как раньше. На
//! НАСТОЯЩЕЙ записи маршрута CAKE (tests/data/routes_2026-10-29, route_common): пулы рынка — записанные, свой пул
//! вселенной — запись записанного пула под другим адресом (форма записи та же); вызовы памяти — настоящие view-вызовы
//! чтения V2 (getReserves записанной пары, ABI IV2Pair).
//! Проверяется: (1) вселенная сняла свой пул и пул рынка — память пула рынка цела, своего — стёрта; рыночный реестр и его
//! версия те же; (2) рынок снял пул — память стёрта (поведение рынка прежнее).
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::pools::{registry, prefetch_memo}, route_common.

mod route_common;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, address};

use arb::core::types::{PoolRef, VenueId};
use arb::venues::bsc_dex::pools::abi_v2v3::IV2Pair;
use arb::venues::bsc_dex::pools::prefetch_memo;
use arb::venues::bsc_dex::pools::registry::Registry;
use route_common::*;

/// Вызов чтения V2 пула `a` (getReserves) — как его пишет книга prefetch. Ошибок нет.
fn call(a: Address) -> Vec<(Address, Bytes)> {
    vec![(a, Bytes::from(IV2Pair::getReservesCall {}.abi_encode()))]
}

#[tokio::test]
async fn universe_retain_keeps_process_memory_of_market_pools() {
    let p = parts().await;
    let v = VenueId("bsc_dex".into());
    let u = Registry::universe("bsc_dex", Some(p.registry.clone()));
    // Свой пул вселенной: записанная пара WBNB-USDT V2 под адресом, которого у рынка нет.
    let own_addr = address!("0x00000000000000000000000000000000000d0d01");
    let mut e = p.registry.get(&PoolRef::Contract(WBNB_USDT_V2)).unwrap();
    e.pool.reference = PoolRef::Contract(own_addr);
    u.put(e);
    // Вселенная держит у себя и копию пула рынка (тот же PoolRef) — retain не должен стереть память рынка.
    let market = PoolRef::Contract(CAKE_USDT_PCS);
    u.put(p.registry.get(&market).unwrap());
    prefetch_memo::put(&v, &market, call(CAKE_USDT_PCS));
    prefetch_memo::put(&v, &PoolRef::Contract(own_addr), call(own_addr));
    let before = (p.registry.version(), p.registry.refs().len());
    u.retain(|_| false);
    assert_eq!(prefetch_memo::get(&v, &market), call(CAKE_USDT_PCS), "вселенная стёрла память пула рынка (К17)");
    assert!(prefetch_memo::get(&v, &PoolRef::Contract(own_addr)).is_empty(), "память своего пула не стёрта");
    assert_eq!((p.registry.version(), p.registry.refs().len()), before, "retain вселенной тронул рынок");
    assert!(u.snapshot().is_empty());
}

#[tokio::test]
async fn market_retain_forgets_as_before() {
    let p = parts().await;
    let v = VenueId("bsc_dex".into());
    let r = PoolRef::Contract(BTCB_WBNB_PCS);
    prefetch_memo::put(&v, &r, call(BTCB_WBNB_PCS));
    p.registry.retain(|e| e.pool.reference != r);
    assert!(prefetch_memo::get(&v, &r).is_empty(), "рынок (peer = None) перестал стирать память снятого пула");
}
