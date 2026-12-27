//! Файл: tests/private_buy_guard_627.rs
//! Что делает: сторож решения 627, снят ДО правок (база 550614dd6): закрытая отправка Ethereum не меняет BSC. Решение 670:
//! в открытый канал Ethereum не уходит ни один обмен, а прочие транзакции идут им с теми же байтами. Проверяет байт в байт тела запросов и подписанные транзакции — обмен (мимо выбора
//! пути, покупка и продажа через выбор пути), чаевые каналу, надбавку и минимум газа, отмену, — список каналов каждой сети и
//! выбор каналов. Код вокруг отправки (сборка, пробы) закрывает tests/private_buy_source_627.rs. Ожидаемые байты посчитаны отдельно от Rust —
//! tests/data/private_buy_627/make.py.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common. Настройки: числа сцены.

mod private_buy_common;

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::{Address, U256};
use serde_json::{Value, json};

use arb::core::types::{Side, TxOutcome};
use arb::gateway::errors::{ErrorCode, GatewayResult};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::txs::{self, Goal};
use arb::venues::bsc_dex::send::{self, Purpose, channels};
use arb::venues::bsc_dex::wallet::nonce::Nonces;
use private_buy_common::{BSC, ETH, Fate, Wire, channel_on, posts, posts_until, raw_of, scene, set, swap};

/// Каналы BSC по порядку до решения 627.
const BSC_CHANNELS: [&str; 14] = [
    "public", "pancake_mev_guard", "club48", "blockrazor", "blockrazor_builder", "blink_merkle", "blink_public", "blink_private",
    "jetbuilder", "nodereal", "nodereal_api", "bloxroute_protect", "bloxroute_cloud", "flashblock",
];

fn before(net: &str) -> BTreeMap<String, Value> {
    let all: Value = serde_json::from_str(include_str!("data/private_buy_627/before.json")).unwrap();
    serde_json::from_value(all[net].clone()).unwrap()
}

/// Прямо через exec/txs.rs — без выбора пути, с целью `goal`.
async fn direct(env: &txs::Env, nonces: &Nonces, goal: Goal) -> GatewayResult<txs::Done> {
    let slot = nonces.acquire(&env.ctx).await.unwrap();
    let send = txs::send(env, &slot, Address::repeat_byte(0x42), vec![0xde, 0xad, 0xbe, 0xef].into(), U256::ZERO, goal, None);
    tokio::time::timeout(Duration::from_secs(20), send).await.expect("итог обмена не пришёл")
}

/// Обмен как в сделке (closed/path.rs trade и submit): сторона None — мимо выбора пути.
async fn go(env: &txs::Env, nonces: &Nonces, side: Option<Side>) -> txs::Done {
    match side {
        Some(side) => swap(env, nonces, side).await.unwrap_or_else(|e| panic!("{side:?}: {}", e.message)),
        None => direct(env, nonces, Goal::Swap).await.unwrap_or_else(|e| panic!("обмен: {}", e.message)),
    }
}

const WAYS: [Option<Side>; 3] = [None, Some(Side::Buy), Some(Side::Sell)];

/// BSC с тремя каналами: бандловый, одиночный и открытый — последний сделку не получает (решение 33).
async fn bsc(name: &str) -> (Arc<Wire>, txs::Env, Nonces) {
    let (w, url, env, nonces) = scene(BSC, name).await;
    channel_on(&env.ctx, &url, "club48", "bundle", None).await;
    channel_on(&env.ctx, &url, "blockrazor", "single", None).await;
    channel_on(&env.ctx, &url, "public", "single", None).await;
    (w, env, nonces)
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bsc_swap_bytes_are_the_same() {
    for (i, way) in WAYS.into_iter().enumerate() {
        let (w, env, nonces) = bsc(&format!("guard-bsc-{i}")).await;
        assert_eq!(go(&env, &nonces, way).await.chain.outcome, TxOutcome::Included);
        assert_eq!(posts(&w, 2).await, before("bsc"), "{way:?}");
    }
}

/// Надбавка к цене узла и минимум цены газа канала.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bsc_gas_price_rules_are_the_same() {
    for (floor, want) in [("0.05", "bsc_markup"), ("1.5", "bsc_floor")] {
        let (w, env, nonces) = bsc(&format!("guard-{want}")).await;
        set(&env.ctx, "send.gas_price_markup_pct", Scope::Venue("bsc_dex".into()), json!("10")).await;
        set(&env.ctx, "channel.min_gas_price_gwei", Scope::Channel("blockrazor".into()), json!(floor)).await;
        go(&env, &nonces, Some(Side::Buy)).await;
        assert_eq!(posts(&w, 2).await, before(want), "{want}");
    }
}

/// Чаевые единственному бандловому каналу: обмен и перевод чаевых — двумя транзакциями одного бандла, в этом порядке.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bsc_channel_tip_is_the_second_transaction_of_the_bundle() {
    for (i, way) in WAYS.into_iter().enumerate() {
        let (w, url, env, nonces) = scene(BSC, &format!("guard-tip-{i}")).await;
        channel_on(&env.ctx, &url, "club48", "bundle", None).await;
        let s = || Scope::Channel("club48".into());
        set(&env.ctx, "channel.tip_bnb", s(), json!("0.001")).await;
        set(&env.ctx, "channel.tip_address", s(), json!(Address::repeat_byte(0x99))).await;
        set(&env.ctx, "channel.tip_enabled", s(), json!(true)).await;
        go(&env, &nonces, way).await;
        assert_eq!(posts(&w, 1).await, before("bsc_tip"), "{way:?}");
    }
}

/// Не вошла за send.max_wait_blocks — отмена с тем же nonce во все каналы, в том числе в открытый (решение 497 R2).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn bsc_cancellation_bytes_are_the_same() {
    let (w, env, nonces) = bsc("guard-cancel").await;
    set(&env.ctx, "send.gas_price_markup_pct", Scope::Venue("bsc_dex".into()), json!("10")).await;
    set(&env.ctx, "channel.min_gas_price_gwei", Scope::Channel("blockrazor".into()), json!("1.5")).await;
    *w.fate.lock().unwrap() = Fate::Cancelled;
    let done = go(&env, &nonces, Some(Side::Buy)).await;
    assert_eq!(done.chain.outcome, TxOutcome::NotIncluded);
    let sent = posts_until(&w, 5).await;
    let want: Value = serde_json::from_str(include_str!("data/private_buy_627/before.json")).unwrap();
    let mut cancelled: Vec<&str> = sent[2..].iter().map(|(id, _)| id.as_str()).collect();
    cancelled.sort_unstable();
    assert_eq!(cancelled, ["blockrazor", "club48", "public"]);
    assert!(sent[2..].iter().all(|(_, body)| json!(raw_of(body)) == want["bsc_cancel"]), "{sent:?}");
}

/// Решение 670: открытый канал Ethereum включён, строителей нет — обмен не уходит ни через выбор пути, ни мимо него. Разрешение —
/// тоже (решение 730). Отзыв и перевод (без чаевых) идут этим каналом, как раньше.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ethereum_open_channel_takes_no_swap() {
    let (w, url, env, nonces) = scene(ETH, "guard-eth").await;
    channel_on(&env.ctx, &url, "ethereum_public", "single", Some("ethereum")).await;
    for way in WAYS {
        let done = match way {
            Some(side) => swap(&env, &nonces, side).await,
            None => direct(&env, &nonces, Goal::Swap).await,
        };
        let e = done.err().unwrap_or_else(|| panic!("{way:?}: обмен ушёл"));
        assert_eq!(e.code, ErrorCode::NotApplicable, "{way:?}: {}", e.message);
    }
    // Котировка, про которую отправка не знает, чья она, — тоже отказ: пропускаются только названные цели.
    let e = direct(&env, &nonces, Goal::Quote).await.err().expect("котировка ушла");
    assert_eq!(e.code, ErrorCode::NotApplicable, "{}", e.message);
    assert!(posts_until(&w, 0).await.is_empty());
    let e = direct(&env, &nonces, Goal::Approve).await.err().expect("разрешение ушло открытым каналом");
    assert_eq!(e.code, ErrorCode::NotApplicable, "{}", e.message);
    assert!(posts_until(&w, 0).await.is_empty());
    let done = direct(&env, &nonces, Goal::Revoke).await.unwrap_or_else(|e| panic!("{}", e.message));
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
