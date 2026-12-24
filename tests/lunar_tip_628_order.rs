//! Файл: tests/lunar_tip_628_order.rs
//! Что проверяет: решение 628, правки критики:
//! - план типа 2 судит те чаевые, с которыми уйдёт транзакция: минимум канала поднял их выше предела — пула в отборе
//!   нет, а не отказ после оплаченного разрешения;
//! - перед ордером предел берётся из записи реестра, узел не спрашивается;
//! - вернулась прежняя реализация, а потом опять та же новая — второе сообщение; ответ отставшего узла его не даёт.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/native_common, tests/data/lunarbase_2026-12-24/tips.json.

mod native_common;

use std::time::Duration;

use alloy_primitives::{Address, U256};
use arb::core::types::{OraclePmmData, PoolState};
use arb::gateway::core_out_must::MustOut;
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::tip_gate;
use arb::venues::bsc_dex::pools::lunar::tip;
use arb::venues::bsc_dex::pools::registry::{Entry, Registry};
use arb::venues::bsc_dex::pools::{impl_change, order_read};
use arb::venues::bsc_dex::send::stats::Stats;
use arb::venues::bsc_dex::send::tx_1559::Fees;
use arb::venues::bsc_dex::send::tx_price::floored;
use arb::venues::bsc_dex::wallet::persist;
use serde_json::{Value, json};

/// Предел чаевых Base из записи сети.
fn limit() -> u64 {
    let all: Value = serde_json::from_str(include_str!("data/lunarbase_2026-12-24/tips.json")).unwrap();
    tip::limit(all["base"]["word"].as_str().unwrap().parse().unwrap()).unwrap().unwrap()
}

fn pool(tip_limit: Option<u64>) -> Entry {
    let mut e = native_common::entry("lunarbase", None);
    e.pool.state = PoolState::OraclePmm(Box::new(OraclePmmData { feasible: true, tip_limit, ..Default::default() }));
    e
}

async fn set(ctx: &Ctx, rows: &[(&str, Value)]) {
    for (k, v) in rows {
        ctx.settings.set(k, Scope::Venue(ctx.place.id.into()), Some(v.clone()), "тест").await.unwrap();
    }
}

#[tokio::test]
async fn channel_floor_above_the_limit_keeps_the_pool_out_of_the_plan() {
    let base = native_common::ctx("628-floor").await.for_place("base_dex");
    let rows = [
        ("dex.chain", json!("base")),
        ("dex.evm_chain_id", json!(8453)),
        ("dex.gas_mode", json!("op_stack_eip1559")),
        ("send.tip_mode", json!("fixed")),
        ("send.priority_fee_gwei", json!("0.001")),
    ];
    set(&base, &rows).await;
    let (block, tip) = (5_003_143u64, 1_000_000u64); // база блока Base 74594021 и чаевые настройки
    let e = pool(Some(limit()));
    // Минимум канала: ниже цены плана; ровно база + предел; на 1 wei выше.
    for (floor, open) in [(0, true), (block + limit(), true), (block + limit() + 1, false)] {
        let price = U256::from((block + tip).max(floor));
        let why = tip_gate::by_price(&base, || Some(U256::from(block)), &e, price);
        assert_eq!(why.is_none(), open, "{floor}: {why:?}");
        // Те же чаевые поставит отправка.
        let f = Fees { max_fee: u128::from(2 * block + tip), tip: u128::from(tip) };
        let sent = floored(f, U256::from(floor), U256::from(block)).unwrap();
        assert_eq!(tip_gate::planned(&base, price, Some(U256::from(block))).unwrap(), U256::from(sent.tip));
    }
    // Базы блока нет — чаевые неизвестны, пул не берётся; пулу без предела она не нужна.
    let price = U256::from(block + tip);
    assert!(tip_gate::by_price(&base, || None, &e, price).unwrap().contains("нет базовой цены блока"));
    assert_eq!(tip_gate::by_price(&base, || panic!("база не нужна"), &pool(None), price), None);
}

#[tokio::test]
async fn before_the_order_the_limit_comes_from_the_registry() {
    // Узел не задан: любой запрос — ошибка.
    let ctx = native_common::ctx("628-order").await;
    let (reg, at) = (Registry::default(), json!("latest"));
    let e = pool(Some(limit()));
    let address = e.pool.reference.address();
    let read = || tip::read(&ctx, &reg, &at, address);
    let empty = order_read::order(&ctx, read()).await.unwrap_err();
    assert_eq!(empty.code, ErrorCode::NoRoute, "{}", empty.message);
    reg.put(e);
    assert_eq!(order_read::order(&ctx, read()).await.unwrap(), Some(limit()));
    let asked = read().await.unwrap_err();
    assert_ne!(asked.code, ErrorCode::NoRoute, "фоновое чтение спрашивает узел: {}", asked.message);
}

#[tokio::test]
async fn the_same_change_after_a_return_is_told_again() {
    let ctx = native_common::ctx("628-return").await;
    let [proxy, old, new] = [1u8, 2, 3].map(|n| Address::repeat_byte(0x70 + n));
    let (tx, mut rx) = tokio::sync::mpsc::channel(8);
    let stats = Stats::default();
    stats.set_out(MustOut::new(tx, &ctx.settings, &ctx.journal));
    persist::set_stats(&ctx.venue().0, stats);
    let mut told = || {
        impl_change::told(&ctx, "lunarbase-bsc", proxy, new, old);
        rx.try_recv().is_ok()
    };
    assert!(told());
    // Сразу после смены «прежняя» — ответ отставшего узла: повтора нет.
    set(&ctx, &[("feed.stale_after_ms", json!(60_000))]).await;
    impl_change::settled(&ctx, proxy);
    assert!(!told());
    // Чтения вперемежку с основного и отставшего узла: от сообщения прошло больше срока, но новую видели недавно.
    set(&ctx, &[("feed.stale_after_ms", json!(1_000))]).await;
    for _ in 0..2 {
        tokio::time::sleep(Duration::from_millis(600)).await;
        impl_change::settled(&ctx, proxy);
        assert!(!told());
    }
    // Новой не видели дольше срока свежести — прежнюю вернул владелец; следующая смена на ту же новую — снова сообщение.
    set(&ctx, &[("feed.stale_after_ms", json!(1))]).await;
    tokio::time::sleep(Duration::from_millis(20)).await;
    impl_change::settled(&ctx, proxy);
    assert!(told());
    assert!(!told());
}
