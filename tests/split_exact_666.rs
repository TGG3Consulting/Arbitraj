//! Файл: tests/split_exact_666.rs
//! Что проверяет: решение 666 — сплит графа отдаёт ровно запрошенное. Запись Т11 № 5 (USDF, Ethereum, настоящие пулы):
//! объёмы 4,22–50,11 с дробью в 28 знаков (комиссия вывода сцены 644) и доля глубины h = 0,7 от них — до правки ложно
//! отказывал почти каждый второй. Настоящая нехватка остаётся нехваткой.
//! Кто вызывает: cargo test. От чего зависит: tests/{cands_common, route_common, upper_common}.

mod cands_common;
mod route_common;
mod upper_common;

use std::path::Path;

use arb::core::types::{RouteMode, Side};
use arb::gateway::errors::ErrorCode;
use cands_common::{Cand, graph};
use rust_decimal::Decimal;
use upper_common::d;

async fn usdf() -> Cand {
    cands_common::load(Path::new("tests/data/t159_cands/ethereum/5")).await
}

#[tokio::test]
async fn every_volume_is_filled_to_the_last_digit() {
    let c = usdf().await;
    let fee = d("0.0173534228172731639728565154");
    let mut shares = [0u32; 6];
    for n in (422..=5011i64)
        .step_by(17)
        .chain([762, 782, 939, 1253, 2507])
    {
        let sold = Decimal::new(n, 2) - fee;
        for qty in [sold, sold / d("0.7")] {
            for side in [Side::Sell, Side::Buy] {
                let q = graph::quote(&c, side, qty, false).await.unwrap();
                assert_eq!(q.fillable_qty, qty, "{side:?}");
                let route = q.route.unwrap();
                assert_eq!(route.mode, RouteMode::Graph);
                shares[route.legs.len()] += 1;
            }
        }
    }
    println!("маршрутов по числу долей: {shares:?}");
    assert!(shares[2..].iter().sum::<u32>() > 0);
}

#[tokio::test]
async fn real_shortage_is_still_a_shortage() {
    let c = usdf().await;
    for qty in ["400000", "9000000"].map(|x| d(x) / d("0.7")) {
        match graph::quote(&c, Side::Sell, qty, false).await {
            Ok(q) => assert!(q.fillable_qty < qty - Decimal::ONE, "{}", q.fillable_qty),
            Err(e) => assert_eq!(e.code, ErrorCode::NoRoute),
        }
    }
}
