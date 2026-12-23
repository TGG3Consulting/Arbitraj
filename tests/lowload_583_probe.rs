//! Файл: tests/lowload_583_probe.rs
//! Что делает: решение 583, части B и D (Т-е, Т-в) на записи маршрута CAKE routes_2026-10-29 (tests/route_common —
//! шесть настоящих пулов, глубина по записанному состоянию):
//! - Т-е (B): порядок прохода налогов (check/probe_order.rs Order) детерминирован и не зависит от порядка списка; каждая
//!   монета ровно раз; монеты с рёбрами графа раньше монет без пулов; монета пула «ждёт» отобранного круга — первой;
//!   снимок «ждёт» сменился во время прохода — не посещённая монета поднимается, посещённая — в again («Перепроверить»);
//!   при сбое головы остаток — не посещённые;
//! - Т-в (D): пул, глубокий ровно в одну сторону (порог — между записанными глубинами сторон), при не заданном
//!   dex.shallow_pools_per_pair в пробу не шёл; ребро графа — идёт кругом на сумме trip (probe_pools_with).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{check::{probe_want, taxes_util}, pools, quote::select}.

mod route_common;

use alloy_primitives::{Address, address};
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::probe_order::Order;
use arb::venues::bsc_dex::check::taxes_util::{probe_pools, probe_pools_with};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::quote::select::{self, Need};

use route_common::{BTCB, CAKE, CAKE_WBNB_PCS, USDT, WBNB};

/// Монета без пулов в реестре (адрес условный).
const LONE: Address = address!("0x0100000000000000000000000000000000000009");

/// Все монеты прохода по порядку Order. Ошибок нет.
async fn walk(p: &Parts, list: &[(Address, String)]) -> Vec<Address> {
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let mut o = Order::new(&pp, list, USDT).await;
    let mut out = Vec::new();
    while let Some((a, _)) = o.next(&pp) {
        out.push(a);
    }
    out
}

fn list() -> Vec<(Address, String)> {
    [(LONE, "LONE"), (WBNB, "BNB"), (CAKE, "CAKE"), (BTCB, "BTCB")]
        .into_iter()
        .map(|(a, t)| (a, t.to_string()))
        .collect()
}

#[tokio::test]
async fn order_is_tiered_and_deterministic() {
    let p = route_common::parts().await;
    let a = walk(&p, &list()).await;
    let mut rev = list();
    rev.reverse();
    assert_eq!(a, walk(&p, &rev).await, "порядок не зависит от порядка списка");
    // Ярус 1 (рёбра графа): без замера — первыми (BTCB, WBNB по адресу), CAKE — с замером записи; затем монета без пулов.
    assert_eq!(a, vec![BTCB, WBNB, CAKE, LONE], "рёбра графа раньше монеты без пулов, старый замер раньше");
    // Пул «ждёт» отобранного круга у WBNB-монеты — она первой.
    p.checks.want().set_wait(vec![(PoolRef::Contract(CAKE_WBNB_PCS), WBNB)]);
    assert_eq!(walk(&p, &list()).await, vec![WBNB, BTCB, CAKE, LONE]);
}

#[tokio::test]
async fn wait_change_mid_pass_and_rest() {
    let p = route_common::parts().await;
    let (tx, _rx) = tokio::sync::mpsc::channel(16);
    let pp = p.pools(tx);
    let mut o = Order::new(&pp, &list(), USDT).await;
    assert_eq!(o.next(&pp).map(|x| x.0), Some(BTCB));
    // Снимок сменился: BTCB уже посещена — в again; LONE ещё нет — поднимается в ярус 0.
    p.checks.want().set_wait(vec![(PoolRef::Contract(CAKE_WBNB_PCS), BTCB), (PoolRef::Contract(LONE), LONE)]);
    assert_eq!(o.next(&pp).map(|x| x.0), Some(LONE));
    assert_eq!(o.again, vec![BTCB]);
    let rest: Vec<Address> = o.rest().into_iter().map(|x| x.0).collect();
    assert_eq!(rest, vec![WBNB, CAKE], "остаток при сбое головы — не посещённые");
    assert_eq!(o.total(), 4);
}

/// Порог глубины и параметры пробного круга (check.probe_usdt, допуск квотера — как t178). Ошибок нет.
async fn limits(p: &Parts, min: Decimal) {
    let v = Scope::Venue("bsc_dex".into());
    for (n, x) in [
        ("dex.min_pool_liquidity_usd", json!(min.to_string())),
        ("check.probe_usdt", json!(20)),
        ("dex.quoter_max_diff_pct", json!(0.11)),
    ] {
        p.ctx.settings.set(n, v.clone(), Some(x), "тест").await.unwrap();
    }
}

#[tokio::test]
async fn one_deep_side_edge_goes_to_probe() {
    // Записанные глубины сторон каждого пула; берётся пул с наибольшей разницей сторон.
    let p = route_common::parts().await;
    let mut best: Option<(Decimal, PoolRef, Address, Decimal)> = None;
    for r in p.registry.refs() {
        let e = p.registry.get(&r).unwrap();
        let d = p.registry.depth().depth(&p.ctx, &p.registry, &p.tokens, &e, 18).unwrap();
        let gap = (d.band.buy - d.band.sell).abs();
        if best.as_ref().is_none_or(|b| gap > b.0) {
            best = Some((gap, r, e.coin, (d.band.buy + d.band.sell) / Decimal::TWO));
        }
    }
    let (gap, r, coin, mid) = best.unwrap();
    assert!(gap > Decimal::ZERO, "у записи есть пул с разной глубиной сторон");
    let p = route_common::parts().await;
    limits(&p, mid).await;
    let e = p.registry.get(&r).unwrap();
    let deep = |n: Need| select::deep_side(&p.ctx, &p.registry, &p.tokens, &e, 18, n).unwrap();
    assert!(deep(Need::Any).is_none(), "одна сторона глубокая");
    assert!(deep(Need::Both).is_some(), "в обе — нет");
    let has = |pools: &[(arb::venues::bsc_dex::pools::registry::Entry, _)]| {
        pools.iter().find(|(x, _)| x.pool.reference == r).map(|(_, a)| *a)
    };
    let (old, _, _) = probe_pools(&p.ctx, &p.registry, &p.tokens, &coin, 18).unwrap();
    assert_eq!(has(&old), None, "до 583: мелкий вне предела пары — не в пробе");
    let (new, _, _) = probe_pools_with(&p.ctx, &p.registry, &p.tokens, &coin, 18, &|x| *x == r).unwrap();
    assert!(has(&new).flatten().is_some(), "ребро графа — проба круга на сумме trip");
}
