//! Файл: tests/cycle_calc_668.rs
//! Что проверяет: решение 668, часть 2 — расчёт кругов прохода вселенной на записи пулов BSC tests/data/routes_2026-10-29:
//! - газ стал другим, пулы прежние — круги берутся из памяти, и сигналы те же, что у полного расчёта с этим газом;
//! - пул круга изменился — из памяти он не берётся: сигналы те же, что у прохода без памяти на том же рынке;
//! - расчёт в потоках (dex_dex.runtime_threads) даёт те же сигналы, что подряд; время каждой части — в итоге прохода;
//! - dex_dex.max_cycles_memory — на базу: при памяти в один круг остаётся лучший круг каждой базы.
//!
//! Условное: цена пула WBNB — USDT V2 сдвинута на 3 %, чтобы на записи были прибыльные круги.
//! Кто вызывает: cargo test (итог прохода общий на процесс — проходы идут одним тестом). От чего зависит: tests/{route_common, calc_668_common}.

mod calc_668_common;
mod route_common;

use alloy_primitives::Address;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::quote::cycle_wait::{BaseSet, Events, Memory};
use calc_668_common::*;
use route_common::*;

#[tokio::test]
async fn known_circles_equal_the_full_calculation() {
    let p = market(&[103]).await;
    let (first, t) = pass(&p, GWEI).await;
    assert_eq!((t["known"].as_u64(), t["threads"].as_u64()), (Some(0), Some(0)), "{t}");
    assert!(["graph", "find", "names", "held", "gate", "lenders", "calc"].iter().all(|k| t[*k].is_u64()), "{t}");

    // Газ вдвое дороже, пулы те же.
    let (known, t) = pass(&p, 2 * GWEI).await;
    assert!(t["known"].as_u64() >= Some(1), "из памяти ничего не взято: {t}");
    let (full, _) = pass(&market(&[103]).await, 2 * GWEI).await;
    same("другой газ", &known, &full);
    assert!(good(&known).iter().zip(&good(&first)).all(|(a, b)| a.1[2] < b.1[2]), "газ дороже, а прибыль не меньше");

    // Пул изменился.
    shift(&p, 101);
    let (moved, _) = pass(&p, 2 * GWEI).await;
    let (full, _) = pass(&market(&[103, 101]).await, 2 * GWEI).await;
    near("пул изменился", &moved, &full);
    // Проверка различает: у кругов через изменившийся пул прежний ответ отстоит от нового дальше допуска.
    let (old, pool) = (good(&known), format!("{:?}", PoolRef::Contract(WBNB_USDT_V2)));
    let through: Vec<_> = good(&moved).into_iter().filter(|x| x.0.contains(&pool)).collect();
    let far =
        |x: &(String, [Decimal; 3])| old.iter().all(|o| o.0 != x.0 || (o.1[1] - x.1[1]).abs() > x.1[1] * TIGHT * Decimal::TEN);
    assert!(!through.is_empty() && through.iter().all(far), "круга через изменившийся пул нет или он прежний: {through:?}");

    // В потоках.
    let other = market(&[103]).await;
    other.ctx.settings.set("dex_dex.runtime_threads", Scope::Global, Some(json!(2)), "тест").await.unwrap();
    let (many, t) = pass(&other, GWEI).await;
    assert!(t["threads"].as_u64() >= Some(1), "потоков не было: {t}");
    same("потоки", &many, &first);
}

/// Круги записи: USDT — CAKE в двух пулах и CAKE — BTCB — WBNB. Лучший у USDT — первый, у BTCB — второй.
#[test]
fn memory_cap_is_per_base() {
    let one = |a: Address, t: Address| (PoolRef::Contract(a), t);
    let mut m = Memory::default();
    m.found(vec![1], vec![one(CAKE_USDT_PCS, USDT), one(CAKE_USDT_UNI, CAKE)], 1.02, true);
    m.found(vec![2], vec![one(CAKE_BTCB_UNI, CAKE), one(BTCB_WBNB_PCS, BTCB), one(CAKE_WBNB_PCS, WBNB)], 1.01, true);
    let b = BaseSet { listed: [USDT, BTCB].into(), loan: false };
    let got = m.due(&Events::default(), (1, 1), &b);
    assert_eq!((got.len(), m.kept.len()), (2, 2), "память в один круг на базу оставила меньше круга на базу");
}
