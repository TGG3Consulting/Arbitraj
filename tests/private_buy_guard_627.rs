//! Файл: tests/private_buy_guard_627.rs
//! Что делает: сторож решения 627, снят ДО правок (база 550614dd6): закрытая отправка покупок Ethereum не меняет BSC и не
//! меняет Ethereum без настроенных строителей. Проверяет тела запросов и подписанные байты обмена байт в байт, список каналов
//! каждой сети и выбор каналов для сделки и пустой отмены. Ожидаемые байты посчитаны отдельно от Rust —
//! tests/data/private_buy_627/make.py.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common. Настройки: числа сцены.

mod private_buy_common;

use std::collections::BTreeMap;
use std::time::Duration;

use alloy_primitives::{Address, U256};
use serde_json::{Value, json};

use arb::core::types::TxOutcome;
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::txs;
use arb::venues::bsc_dex::send::{self, Purpose, channels};
use private_buy_common::{BSC, ETH, Wire, channel_on, scene, set};

/// Каналы BSC по порядку до решения 627.
const BSC_CHANNELS: [&str; 14] = [
    "public", "pancake_mev_guard", "club48", "blockrazor", "blockrazor_builder", "blink_merkle", "blink_public", "blink_private",
    "jetbuilder", "nodereal", "nodereal_api", "bloxroute_protect", "bloxroute_cloud", "flashblock",
];

fn before(net: &str) -> BTreeMap<String, Value> {
    let all: Value = serde_json::from_str(include_str!("data/private_buy_627/before.json")).unwrap();
    serde_json::from_value(all[net].clone()).unwrap()
}

/// Ждёт `n` отправок (полосы каналов идут параллельно) и отдаёт их по каналам.
async fn posts(w: &Wire, n: usize) -> BTreeMap<String, Value> {
    for _ in 0..500 {
        if w.posts.lock().unwrap().len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    let all = w.posts.lock().unwrap().clone();
    assert_eq!(all.len(), n, "лишняя или пропавшая отправка: {all:?}");
    all.into_iter().collect()
}

async fn swap(env: &txs::Env, nonces: &arb::venues::bsc_dex::wallet::nonce::Nonces) -> txs::Done {
    let slot = nonces.acquire(&env.ctx).await.unwrap();
    let send = txs::send(env, &slot, Address::repeat_byte(0x42), vec![0xde, 0xad, 0xbe, 0xef].into(), U256::ZERO, true, None);
    let done = tokio::time::timeout(Duration::from_secs(20), send).await.expect("итог обмена не пришёл");
    done.unwrap_or_else(|e| panic!("обмен: {}", e.message))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bsc_swap_bytes_are_the_same() {
    let (w, url, env, nonces) = scene(BSC, "guard-bsc").await;
    channel_on(&env.ctx, &url, "club48", "bundle", None).await;
    channel_on(&env.ctx, &url, "blockrazor", "single", None).await;
    // Открытый канал включён, но сделку не получает (решение 33).
    channel_on(&env.ctx, &url, "public", "single", None).await;
    let done = swap(&env, &nonces).await;
    assert_eq!(done.chain.outcome, TxOutcome::Included);
    assert_eq!(posts(&w, 2).await, before("bsc"));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ethereum_swap_bytes_are_the_same_without_builders() {
    let (w, url, env, nonces) = scene(ETH, "guard-eth").await;
    channel_on(&env.ctx, &url, "ethereum_public", "single", Some("ethereum")).await;
    let done = swap(&env, &nonces).await;
    assert_eq!(done.chain.outcome, TxOutcome::Included);
    assert_eq!(posts(&w, 1).await, before("ethereum"));
}

#[tokio::test]
async fn channel_lists_and_choice_are_the_same() {
    let (_, url, env, _) = scene(BSC, "guard-list-bsc").await;
    let ids = |env: &txs::Env| channels::of(&env.ctx).map(|c| c.id).collect::<Vec<_>>();
    assert_eq!(ids(&env), BSC_CHANNELS);
    let pick = |env: &txs::Env, p| send::select_for(&env.ctx, &env.stats, p).map(|r| r.iter().map(|r| r.ch.id).collect::<Vec<_>>());
    channel_on(&env.ctx, &url, "public", "single", None).await;
    // Частного готового нет: сделка — отказ, пустая отмена — в открытый (решение 497 R2).
    assert_eq!(pick(&env, Purpose::Deal).unwrap_err().code, ErrorCode::NotConfigured);
    assert_eq!(pick(&env, Purpose::EmptyCancel).unwrap(), ["public"]);
    channel_on(&env.ctx, &url, "club48", "bundle", None).await;
    assert_eq!(pick(&env, Purpose::Deal).unwrap(), ["club48"]);
    assert_eq!(pick(&env, Purpose::EmptyCancel).unwrap(), ["public", "club48"]);

    let (_, url, env, _) = scene(ETH, "guard-list-eth").await;
    channel_on(&env.ctx, &url, "ethereum_public", "single", Some("ethereum")).await;
    assert_eq!(ids(&env), ["ethereum_public"]);
    for purpose in [Purpose::Deal, Purpose::EmptyCancel] {
        assert_eq!(pick(&env, purpose).unwrap(), ["ethereum_public"]);
    }
    set(&env.ctx, "channel.enabled", Scope::Channel("ethereum_public".into()), json!(false)).await;
    assert_eq!(pick(&env, Purpose::Deal).unwrap_err().code, ErrorCode::NotConfigured);
}
