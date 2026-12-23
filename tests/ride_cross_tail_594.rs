//! Файл: tests/ride_cross_tail_594.rs
//! Что делает: решение 594 — хвост проданного (core/ride_cross_tail.rs) на настоящем ядре и записанных пулах CAKE 29.10:
//! учёт сделки уже без проданного, а пулы ещё старые; блок продажи известен и нет; предел feed.stale_after_ms.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, tests/cross_common, arb::core.

mod cross_common;
mod route_common;

use arb::core::deal::Step;
use arb::core::op_error::OpError;
use arb::core::{coin_ride, credit_lock, ride_cross};
use rust_decimal::Decimal;

use cross_common::live::{boarded, dir, pool_event, sale, stale, start, step, v};
use cross_common::d;
use route_common::{BTCB_WBNB_PCS, CAKE, CAKE_USDT_UNI, WBNB_USDT_V2};

/// T-C6: учёт уже без проданного, пул ещё старый — проданное впереди; пул догнал блок продажи — снято.
#[tokio::test]
async fn sold_stays_ahead_until_pools_catch_up() {
    let (core, p) = start("tail").await;
    stale(&p, Some(60_000)).await;
    let cake = dir("CAKE", CAKE, "mexc", "bsc_dex");
    let pools = [BTCB_WBNB_PCS, WBNB_USDT_V2];
    let mut x = boarded(&core, &p, "D1", "3", &pools).await;
    x.at = v("bsc_dex");
    step(&core, &mut x, Step::Selling).await;
    for a in pools {
        pool_event(&core, &p, a, 100);
    }
    let r = sale(&p, &x, &pools, Some(101));
    credit_lock::selling(&core, &x, async { Ok::<_, OpError>(r) }).await.unwrap();
    let a = ride_cross::pending(&core, &cake);
    assert_eq!(a.iter().map(|t| t.qty).collect::<Vec<_>>(), [d("3")]);
    pool_event(&core, &p, BTCB_WBNB_PCS, 101);
    assert!(!ride_cross::none(&core, &cake), "второй пул ещё на блоке 100");
    pool_event(&core, &p, WBNB_USDT_V2, 101);
    assert!(ride_cross::none(&core, &cake));
    assert!(ride_cross::pending(&core, &cake).is_empty());
}

/// Блок продажи неизвестен — до первого блока после неё; срок вышел или не задан — хвоста нет, `none` снимает его сам.
#[tokio::test]
async fn tail_without_a_block_and_the_time_limit() {
    let (core, p) = start("blind").await;
    let cake = dir("CAKE", CAKE, "mexc", "bsc_dex");
    let pools = [BTCB_WBNB_PCS, WBNB_USDT_V2];
    let sell = async |id: &str| {
        let mut x = boarded(&core, &p, id, "3", &pools).await;
        x.at = v("bsc_dex");
        step(&core, &mut x, Step::Selling).await;
        let r = sale(&p, &x, &pools, None);
        credit_lock::selling(&core, &x, async { Ok::<_, OpError>(r) }).await.unwrap();
        x.qty = Decimal::ZERO;
        step(&core, &mut x, Step::Closed).await;
        coin_ride::release(&core, &arb::core::coin_key::CoinKey::of(&x.direction.asset), Some(id));
    };
    sell("D1").await;
    assert!(ride_cross::none(&core, &cake), "feed.stale_after_ms не задана — хвост не держим");
    stale(&p, Some(60_000)).await;
    sell("D2").await;
    assert!(!ride_cross::none(&core, &cake));
    // Событие другого пула площадки после продажи — первый блок после неё.
    pool_event(&core, &p, CAKE_USDT_UNI, 200);
    assert!(ride_cross::none(&core, &cake));
    stale(&p, Some(1)).await;
    sell("D3").await;
    tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    assert!(ride_cross::none(&core, &cake));
}
