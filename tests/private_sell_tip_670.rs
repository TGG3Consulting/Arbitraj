//! Файл: tests/private_sell_tip_670.rs
//! Что проверяет: решение 670 — свои настройки закрытой продажи: send.sell_tip_gwei не задана — нижние чаевые и одно событие за запуск;
//! задана — эти чаевые, а у покупки прежние; send.sell_target_blocks — своё число блоков подряд, у покупки — send.bundle_max_blocks.
//! Один тест на файл: «уже сказано» — память процесса.
//! Кто вызывает: cargo test. От чего зависит: tests/{private_buy_common, private_sell_common}. Настройки: числа сцены.

mod private_buy_common;
mod private_sell_common;

use std::time::Duration;

use alloy::consensus::{Transaction, TxEnvelope};
use alloy::eips::eip2718::Decodable2718;
use alloy_primitives::hex;
use serde_json::json;

use arb::core::types::Side;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::txs::Env;
use arb::venues::bsc_dex::wallet::nonce::Nonces;
use private_buy_common::{Wire, builders_on, posts_until, raw_of, set, swap_of};
use private_sell_common::{events, said};

/// Обмен `side`; возвращает чаевые за газ и сколько отправок прибавилось (их ждут `n`).
async fn go(w: &Wire, env: &Env, nonces: &Nonces, (side, tag): (Side, u8), n: usize) -> (u128, usize) {
    let was = w.posts.lock().unwrap().len();
    swap_of(env, nonces, side, tag).await.unwrap_or_else(|e| panic!("{}", e.message));
    let all = posts_until(w, was + n).await;
    let raw = hex::decode(raw_of(&all[was].1)).unwrap();
    let tx = TxEnvelope::decode_2718(&mut raw.as_slice()).unwrap();
    (tx.max_priority_fee_per_gas().unwrap(), all.len() - was)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sale_has_its_own_tip_and_target() {
    let (w, env, nonces) = builders_on("selltip670").await;
    let mut out = events(&env);
    let venue = || Scope::Venue("eth_dex".into());
    // Нижние сцены — 0,1 gwei.
    assert_eq!(go(&w, &env, &nonces, (Side::Sell, 1), 5).await, (100_000_000, 5));
    assert_eq!(go(&w, &env, &nonces, (Side::Sell, 2), 5).await, (100_000_000, 5));
    assert_eq!(said(&mut out, "send.sell_tip_unset", Duration::from_millis(300)).await.len(), 1);

    set(&env.ctx, "send.sell_tip_gwei", venue(), json!("0.2")).await;
    set(&env.ctx, "send.sell_target_blocks", venue(), json!(2)).await;
    assert_eq!(go(&w, &env, &nonces, (Side::Sell, 3), 10).await, (200_000_000, 10));
    assert_eq!(go(&w, &env, &nonces, (Side::Buy, 4), 5).await, (100_000_000, 5));
    // Ниже нижних не бывает.
    set(&env.ctx, "send.sell_tip_gwei", venue(), json!("0.01")).await;
    assert_eq!(go(&w, &env, &nonces, (Side::Sell, 5), 10).await.0, 100_000_000);
    assert!(said(&mut out, "send.sell_tip_unset", Duration::from_millis(300)).await.is_empty());
}
