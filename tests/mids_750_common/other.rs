//! Файл: tests/mids_750_common/other.rs
//! Что делает: решение 750 — сцена случая и условная монета X с парой «X — SPCXB»: у пары MARSCOIN — SPCXB на пути к X монеты сделки
//! нет (роль Inner, quote/pool_role.rs).
//! Кто вызывает: tests/mids_750_{inner, exit}.rs. От чего зависит: tests/route_common, mod.rs.

use alloy_primitives::{Address, U256, address};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{PoolRef, PoolState, Quote};
use arb::venues::bsc_dex::parts::Parts;

use super::{SPCXB, facts, pool_taxes, scene, set};

/// Условная монета X и её пара с SPCXB.
pub const X: Address = address!("0xf700000000000000000000000000000000000001");
pub const X_PAIR: PoolRef = PoolRef::Contract(address!("0x00000000000000000000000000000000000000f7"));

/// Сцена случая и пара «X — SPCXB» без налога, X ≈ 1 USDT.
pub async fn place(spcxb_first: bool) -> Parts {
    let p = scene(spcxb_first).await;
    set(&p, "smart.max_splits", json!(1)).await;
    p.tokens.remember_decimals(X, 18);
    let PoolRef::Contract(at) = X_PAIR else { panic!("адрес") };
    let mut e = super::super::route_common::base("pancakeswap_v2", Some(2500), at, X, SPCXB);
    let units = |n: u64| U256::from(n) * U256::from(10u64).pow(U256::from(18u64));
    (e.pool.state, e.ticker) = (PoolState::V2 { reserve0: units(10_000), reserve1: units(1_540_000) }, "X".into());
    assert_eq!(e.pool.token0, SPCXB);
    p.registry.put(e);
    facts(&p, &X_PAIR, pool_taxes(Decimal::ZERO, Decimal::ZERO));
    p
}

/// Пулы маршрута котировки по порядку. Паника — маршрута нет.
pub fn pools(q: &Quote) -> Vec<PoolRef> {
    q.route.as_ref().unwrap().legs.iter().flat_map(|l| l.hops.iter().map(|h| h.pool.clone())).collect()
}

/// Пул закрыт сверкой с квотером в обе стороны. Ошибок нет.
pub fn close(p: &Parts, r: &PoolRef) {
    p.checks.update_pool(r, |f| (f.quoter.buy, f.quoter.sell) = (Some(Err("закрыт тестом".into())), Some(Err("закрыт тестом".into()))));
}
