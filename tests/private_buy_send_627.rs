//! Файл: tests/private_buy_send_627.rs
//! Что делает: решение 627 — закрытая отправка покупок Ethereum строителям (closed/*). Проверяет: покупка уходит всем
//! строителям бандлом на следующий блок и никуда больше; байты обмена те же, что в открытом канале; продажа и покупка без
//! строителей — прежним путём; отказ всех строителей, невход и откат; отмена не шлётся никогда. Строители здесь — локальные
//! адреса, ответы — примеры из их документации.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common, arb::venues::bsc_dex::closed. Настройки: числа сцены.

mod private_buy_common;

use std::sync::Arc;
use std::time::Duration;

use alloy_primitives::{Address, Signature, keccak256};
use serde_json::json;

use arb::core::types::{Side, TxOutcome};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::builders;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::txs::Env;
use arb::venues::bsc_dex::wallet::nonce::Nonces;
use private_buy_common::{BSC, ETH, Fate, HEAD, Wire, channel_on, posts, raw_of, scene, set, swap};

const BUNDLE_HASH: &str = r#"{"result":{"bundleHash":"0x164d7d41f24b7f333af3b4a70b690cf93f636227165ea2b699fbb7eed09c46c7"},"error":null,"id":1}"#;

/// Подписанный обмен открытого канала — запись до правок 627.
fn recorded() -> String {
    let all: serde_json::Value = serde_json::from_str(include_str!("data/private_buy_627/before.json")).unwrap();
    raw_of(&all["ethereum"]["ethereum_public"])
}

/// Ethereum: открытый канал и все пять строителей включены, бандл — на один блок.
async fn ready(name: &str) -> (Arc<Wire>, Env, Nonces) {
    let (w, url, env, nonces) = scene(ETH, name).await;
    channel_on(&env.ctx, &url, "ethereum_public", "single", Some("ethereum")).await;
    set(&env.ctx, "send.bundle_max_blocks", Scope::Venue("eth_dex".into()), json!(1)).await;
    for b in &builders::ALL {
        channel_on(&env.ctx, &url, b.id, "bundle", None).await;
        w.replies.lock().unwrap().insert(b.id.into(), (200, BUNDLE_HASH.into()));
    }
    (w, env, nonces)
}

fn enabled(c: &Ctx, id: &str) -> bool {
    c.settings.flag_in("channel.enabled", &Scope::Channel(id.into())).unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn purchase_goes_to_every_builder_for_the_next_block_only() {
    let (w, env, nonces) = ready("send-buy").await;
    let done = swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(done.chain.outcome, TxOutcome::Included);
    assert!(done.cancel.is_none() && done.cancels.is_empty());
    let sent = posts(&w, 5).await;
    for b in &builders::ALL {
        let body = &sent[b.id];
        assert_eq!(body["method"], "eth_sendBundle");
        // Точный блок, ни одного разрешённого отката, те же подписанные байты, что в открытом канале.
        assert_eq!(body["params"], json!([{"txs": [recorded()], "blockNumber": format!("{:#x}", HEAD + 1)}]), "{}", b.id);
    }
    // Подпись запроса — только там, где её ждут, ключом кошелька сделки.
    let signed = w.signatures.lock().unwrap().clone();
    assert_eq!(signed.keys().collect::<Vec<_>>(), ["eth_buildernet", "eth_quasar"]);
    for (id, head) in signed {
        let (who, sig) = head.split_once(':').unwrap();
        let body = serde_json::to_string(&sent[&id]).unwrap();
        let hash = keccak256(body.as_bytes()).to_string();
        let got = sig.parse::<Signature>().unwrap().recover_address_from_msg(hash.as_bytes()).unwrap();
        assert_eq!(got, who.parse::<Address>().unwrap(), "{id}");
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn sale_and_unconfigured_purchase_keep_the_open_channel() {
    let (w, env, nonces) = ready("send-sell").await;
    swap(&env, &nonces, Side::Sell).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(raw_of(&posts(&w, 1).await["ethereum_public"]), recorded());

    // Все строители выключены — покупка идёт как до решения 627.
    let (w, env, nonces) = ready("send-off").await;
    for b in &builders::ALL {
        set(&env.ctx, "channel.enabled", Scope::Channel(b.id.into()), json!(false)).await;
    }
    swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(raw_of(&posts(&w, 1).await["ethereum_public"]), recorded());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn builders_are_not_for_other_networks() {
    let (w, url, env, nonces) = scene(BSC, "send-bsc").await;
    channel_on(&env.ctx, &url, "blockrazor", "single", None).await;
    channel_on(&env.ctx, &url, "eth_titan", "bundle", None).await;
    swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(posts(&w, 1).await.keys().collect::<Vec<_>>(), ["blockrazor"]);
    assert!(builders::infos(&env.ctx).is_empty());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusal_of_all_builders_frees_the_wallet_without_the_open_channel() {
    let (w, env, nonces) = ready("send-refuse").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    for b in &builders::ALL {
        w.replies.lock().unwrap().insert(b.id.into(), (200, r#"{"jsonrpc":"2.0","result":null,"id":1}"#.into()));
    }
    let e = swap(&env, &nonces, Side::Buy).await.err().expect("отказали все");
    assert_eq!(e.code, ErrorCode::ChannelRejected);
    assert!(!posts(&w, 5).await.contains_key("ethereum_public"));
    assert!(nonces.not_halted(&env.ctx).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missed_bundle_costs_nothing_and_is_never_cancelled() {
    let (w, env, nonces) = ready("send-miss").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    // Один строитель не ответил ясно: бандл привязан к блоку, невходу это не мешает.
    w.replies.lock().unwrap().insert("eth_titan".into(), (502, "<html>".into()));
    let done = swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(done.chain.outcome, TxOutcome::NotIncluded);
    assert!(done.chain.cancel_hash.is_none());
    // Ни отмены, ни повтора: только пять бандлов.
    assert!(!posts(&w, 5).await.contains_key("ethereum_public"));
    // «Свободен» решает nonce на блоке выше последнего целевого, а не latest.
    let tags = w.tags.lock().unwrap().clone();
    let last = tags.last().unwrap().as_str().unwrap();
    let at = u64::from_str_radix(last.trim_start_matches("0x"), 16).unwrap_or_else(|_| panic!("nonce прочитан на {last}"));
    assert!(at > HEAD + 1, "{at}");
    assert!(nonces.not_halted(&env.ctx).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn builder_that_included_a_revert_is_switched_off() {
    for (extra, off) in [("Titan (titanbuilder.xyz)", 1), ("Zeus (zeusbuilder.xyz)", 5)] {
        let (w, env, nonces) = ready(&format!("send-revert-{off}")).await;
        *w.fate.lock().unwrap() = Fate::Reverted;
        *w.extra.lock().unwrap() = extra.into();
        let done = swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(done.chain.outcome, TxOutcome::Reverted);
        let count = || builders::ALL.iter().filter(|b| !enabled(&env.ctx, b.id)).count();
        for _ in 0..500 {
            if count() >= off {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert_eq!(count(), off, "{extra}");
        assert!(!enabled(&env.ctx, "eth_titan"));
        assert!(enabled(&env.ctx, "ethereum_public"));
    }
}
