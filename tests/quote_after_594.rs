//! Файл: tests/quote_after_594.rs
//! Что делает: решение 594 — котировка продажи после своих идущих продаж других монет (quote/after.rs) на записанных
//! пулах CAKE 29.10 (tests/data/routes_2026-10-29, блок 130521896): общий последний хоп V2, общий пул V3, разность
//! против настоящего состояния, нет общих пулов, край карты тиков, время счёта.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, tests/cross_common, arb::venues::bsc_dex::quote.

mod cross_common;
mod route_common;

use std::sync::Arc;
use std::time::{Duration, Instant};

use alloy_primitives::{Address, U256};
use arb::core::types::PoolState;
use arb::gateway::errors::ErrorCode;
use arb::gateway::quote_ahead::{AheadSell, EDGE};
use arb::venues::bsc_dex::num;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::{pool_after, pool_quote};
use rust_decimal::Decimal;

use cross_common::{asset, cake_quote, d, edge, entry, route, same, units};
use route_common::{
    BTCB, BTCB_WBNB_PCS, CAKE, CAKE_BTCB_UNI, CAKE_USDT_PCS, CAKE_USDT_UNI, CAKE_WBNB_PCS, USDT,
    WBNB, WBNB_USDT_V2,
};

/// Выход пула записи (или пула с другим состоянием) на точный вход.
fn out(p: &Parts, e: &Entry, token_in: Address, x: U256) -> U256 {
    let r = pool_quote::swap(&p.ctx, e, token_in, true, x).unwrap();
    assert!(r.complete);
    r.amount_out
}

/// Идущая продажа BTCB через пулы записи.
fn btcb(p: &Parts, qty: &str, pools: &[Address]) -> AheadSell {
    AheadSell {
        deal: "D-BTCB".into(),
        asset: asset("BTCB", BTCB),
        qty: d(qty),
        route: Arc::new(route(p, pools)),
    }
}

/// getAmountOut пары V2 с комиссией 0,25 % (PancakeLibrary): независимо от кода бота.
fn v2_out(x: U256, rin: U256, rout: U256) -> U256 {
    let f = x * U256::from(9975u32);
    f * rout / (rin * U256::from(10_000u32) + f)
}

/// T-C1: общий последний хоп V2 (WBNB → USDT): выход — getAmountOut на резервах после чужого обмена, до единицы.
#[tokio::test]
async fn shared_v2_hop_uses_reserves_after_the_other_sale() {
    let p = route_common::parts().await;
    let pair = entry(&p, WBNB_USDT_V2);
    assert_eq!((pair.pool.token0, pair.pool.token1), (USDT, WBNB));
    let PoolState::V2 { reserve0, reserve1 } = pair.pool.state else {
        panic!("пара V2");
    };
    let (theirs, mine) = (d("3"), d("1500"));
    let their_bnb = out(&p, &entry(&p, BTCB_WBNB_PCS), BTCB, units(theirs));
    let my_bnb = out(&p, &entry(&p, CAKE_WBNB_PCS), CAKE, units(mine));
    let their_usdt = v2_out(their_bnb, reserve1, reserve0);
    let before = v2_out(my_bnb, reserve1, reserve0);
    let after = v2_out(my_bnb, reserve1 + their_bnb, reserve0 - their_usdt);
    assert!(after < before);

    let avg = num::to_decimal(before, 18).unwrap() / mine;
    let q = cake_quote(&p, mine, avg, &[CAKE_WBNB_PCS, WBNB_USDT_V2]);
    let ahead = [btcb(&p, "3", &[BTCB_WBNB_PCS, WBNB_USDT_V2])];
    let got = p.quoting().after_outputs(&q, &ahead).unwrap().unwrap();
    assert_eq!(units(got.0), before);
    assert_eq!(units(got.1), after);
    let r = p.quoting().after(&q, &ahead).unwrap();
    assert_eq!(r.avg_price, avg * (got.1 / got.0));
    assert!(r.avg_price < q.avg_price);
    // Остальное в котировке прежнее.
    let mut back = r.clone();
    back.avg_price = q.avg_price;
    assert!(same(&back, &q));
}

/// T-C2, T-C3: общий пул V3 CAKE-USDT — выход на состоянии после чужого обмена; разность S(p + x) − S(p) на том же
/// пуле сходится с ним до единиц округления.
#[tokio::test]
async fn shared_v3_pool_uses_state_after_the_other_sale() {
    let p = route_common::parts().await;
    let pool = entry(&p, CAKE_USDT_UNI);
    // В записи пул CAKE-BTCB стоит ≈ 27 единиц второй монеты за CAKE: 1000 дают ≈ 37 CAKE.
    let (theirs, mine) = (d("1000"), units(d("800")));
    let their_cake = out(&p, &entry(&p, CAKE_BTCB_UNI), BTCB, units(theirs));
    let (_, st) = pool_after::apply(&p.ctx, &pool, CAKE, their_cake).unwrap();
    let mut moved = pool.clone();
    moved.pool.state = st;
    let before = out(&p, &pool, CAKE, mine);
    let after = out(&p, &moved, CAKE, mine);
    assert!(after < before);

    let q = cake_quote(&p, d("800"), Decimal::ONE, &[CAKE_USDT_UNI]);
    let ahead = [btcb(&p, "1000", &[CAKE_BTCB_UNI, CAKE_USDT_UNI])];
    let got = p.quoting().after_outputs(&q, &ahead).unwrap().unwrap();
    assert_eq!((units(got.0), units(got.1)), (before, after));

    let diff = out(&p, &pool, CAKE, their_cake + mine) - out(&p, &pool, CAKE, their_cake);
    // Расхождение — округление шагов цикла по тикам, меньше 1e-9 суммы (записи R-C — tests/two_swaps_594.rs).
    let part = after / U256::from(1_000_000_000u64);
    assert!(diff.abs_diff(after) <= part, "{diff} против {after}");
}

/// T-C4: общих пулов нет, чужих нет, котировка без маршрута — та же котировка.
#[tokio::test]
async fn no_common_pool_keeps_the_quote() {
    let p = route_common::parts().await;
    let q = cake_quote(&p, d("800"), d("2.5"), &[CAKE_USDT_PCS]);
    let far = [btcb(&p, "3", &[BTCB_WBNB_PCS, WBNB_USDT_V2])];
    assert!(same(&p.quoting().after(&q, &far).unwrap(), &q));
    assert!(same(&p.quoting().after(&q, &[]).unwrap(), &q));
    let mut bare = q.clone();
    bare.route = None;
    let near = [btcb(&p, "0.2", &[CAKE_BTCB_UNI, CAKE_USDT_PCS])];
    assert!(same(&p.quoting().after(&bare, &near).unwrap(), &bare));
    // Встречный обмен (USDT → CAKE в нашем пуле) цену не улучшает.
    let mut back = btcb(&p, "1000", &[CAKE_USDT_PCS]);
    back.asset = asset("USDT", USDT);
    assert!(same(&p.quoting().after(&q, &[back]).unwrap(), &q));
}

/// Край прочитанной карты тиков: наш объём исполним на пуле как есть, после чужого — нет: NoRoute с причиной.
#[tokio::test]
async fn edge_of_the_tick_map_is_a_refusal() {
    let p = route_common::parts().await;
    let q = cake_quote(&p, edge(&p, CAKE_USDT_UNI), Decimal::ONE, &[CAKE_USDT_UNI]);
    let ahead = [btcb(&p, "1000", &[CAKE_BTCB_UNI, CAKE_USDT_UNI])];
    let e = p.quoting().after(&q, &ahead).unwrap_err();
    assert_eq!(e.code, ErrorCode::NoRoute);
    assert!(e.message.contains(EDGE) && e.message.contains("D-BTCB"), "{}", e.message);
}

/// T-C7: счёт зовётся на каждой точке подбора — время одного вызова с двумя чужими сделками (наименьшее из двадцати).
#[tokio::test]
async fn one_call_is_cheap() {
    let p = route_common::parts().await;
    let q = cake_quote(&p, d("1500"), Decimal::ONE, &[CAKE_WBNB_PCS, WBNB_USDT_V2]);
    let ahead = [
        btcb(&p, "3", &[BTCB_WBNB_PCS, WBNB_USDT_V2]),
        btcb(&p, "1", &[CAKE_BTCB_UNI, CAKE_WBNB_PCS, WBNB_USDT_V2]),
    ];
    let quoting = p.quoting();
    let best = (0..20)
        .map(|_| {
            let t = Instant::now();
            assert!(quoting.after(&q, &ahead).unwrap().avg_price < Decimal::ONE);
            t.elapsed()
        })
        .min()
        .unwrap();
    println!("quote_after: {best:?}");
    // Сборка тестов без оптимизации; предел — с большим запасом, чтобы поймать только ошибку порядка.
    assert!(best < Duration::from_millis(20), "{best:?}");
}
