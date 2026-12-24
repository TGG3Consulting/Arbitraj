//! Файл: tests/private_buy_track_627.rs
//! Что делает: решение 627 — чем кончается закрытая отправка (closed/{send, track}.rs): отказ всех строителей, сбой всех
//! строителей при вошедшем бандле, невход, два целевых блока, чужая транзакция на том же nonce, узел без ответа. Нигде нет
//! отмены и повтора в открытый канал. Строители — локальные адреса.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common, arb::venues::bsc_dex::closed. Настройки: числа сцены.

mod private_buy_common;

use serde_json::json;

use arb::core::types::{Side, TxOutcome};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use private_buy_common::{Fate, HEAD, Wire, builders_on, posts, reply_all, set, swap};

/// Номер блока, на котором последний раз читали nonce. Паника — читали «latest».
fn nonce_block(w: &Wire) -> u64 {
    let tag = w.tags.lock().unwrap().last().unwrap().as_str().unwrap().to_string();
    u64::from_str_radix(tag.trim_start_matches("0x"), 16).unwrap_or_else(|_| panic!("nonce прочитан на {tag}"))
}

/// Ясный отказ всех: «не вошла», а не ошибка канала — ядро не считает её ошибкой площадки подряд.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn refusal_of_all_builders_is_a_miss() {
    let (w, env, nonces) = builders_on("track-refuse").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    reply_all(&w, 200, r#"{"jsonrpc":"2.0","result":null,"id":1}"#);
    let done = swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(done.chain.outcome, TxOutcome::NotIncluded);
    assert!(!posts(&w, 5).await.contains_key("ethereum_public"));
    assert!(nonces.not_halted(&env.ctx).is_ok());
}

/// Все ответили сбоем, а бандл вошёл: покупка в учёте. Сбой с телом JSON-RPC — тоже не отказ.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failure_of_all_builders_does_not_lose_an_included_purchase() {
    let (w, env, nonces) = builders_on("track-5xx").await;
    reply_all(&w, 503, r#"{"jsonrpc":"2.0","id":1,"error":{"code":-32000,"message":"overloaded"}}"#);
    let done = swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(done.chain.outcome, TxOutcome::Included);
    assert!(done.receipt.is_some());
    assert_eq!(done.chain.channels.len(), 5);
}

/// Невход ничего не стоит: ни отмены, ни повтора. «Свободен» решает nonce на блоке выше последнего целевого, а не latest.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn missed_bundle_is_never_cancelled() {
    let (w, env, nonces) = builders_on("track-miss").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    // Один строитель не ответил ясно: бандл привязан к блоку, невходу это не мешает.
    w.replies.lock().unwrap().insert("eth_titan".into(), (502, "<html>".into()));
    let done = swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(done.chain.outcome, TxOutcome::NotIncluded);
    assert!(done.chain.cancel_hash.is_none());
    assert!(!posts(&w, 5).await.contains_key("ethereum_public"));
    assert!(nonce_block(&w) > HEAD + 1);
    assert!(nonces.not_halted(&env.ctx).is_ok());
}

/// send.bundle_max_blocks = 2: по бандлу на каждый блок, кошелёк ждёт второго.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_target_blocks_are_two_bundles() {
    let (w, env, nonces) = builders_on("track-two").await;
    set(&env.ctx, "send.bundle_max_blocks", Scope::Venue("eth_dex".into()), json!(2)).await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let done = swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(done.chain.outcome, TxOutcome::NotIncluded);
    let sent = w.posts.lock().unwrap().clone();
    assert_eq!(sent.len(), 10);
    for block in [HEAD + 1, HEAD + 2] {
        let want = json!(format!("{block:#x}"));
        assert_eq!(sent.iter().filter(|(_, b)| b["params"][0]["blockNumber"] == want).count(), 5, "{block}");
    }
    assert!(nonce_block(&w) > HEAD + 2);
}

/// Nonce занят, а квитанции нашей транзакции нет — «вытеснена», а не «свободен».
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn nonce_taken_by_another_transaction_is_not_a_miss() {
    let (w, env, nonces) = builders_on("track-foreign").await;
    *w.fate.lock().unwrap() = Fate::Foreign;
    let done = swap(&env, &nonces, Side::Buy).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(done.chain.outcome, TxOutcome::Replaced);
}

/// Узел не знает nonce на новом блоке: исход неизвестен, очередь стоит — «свободен» без доказательства не объявляется.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn silent_node_never_frees_the_wallet() {
    let (w, env, nonces) = builders_on("track-silent").await;
    set(&env.ctx, "send.queue_max_wait_s", Scope::Venue("eth_dex".into()), json!(1)).await;
    *w.fate.lock().unwrap() = Fate::Lagging;
    let e = swap(&env, &nonces, Side::Buy).await.err().expect("исход не установлен");
    assert_eq!(e.code, ErrorCode::OutcomeUnknown);
    assert!(e.pending.is_some() && e.tx.is_some());
    assert!(nonces.not_halted(&env.ctx).is_err());
}
