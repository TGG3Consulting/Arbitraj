//! Файл: tests/private_approve_730.rs
//! Что делает: решение 730 — разрешение (approve) перед обменом в Ethereum уходит только строителям. Открытый канал сцены включён и
//! разрешённых к нему отправок не получает: не вошло — повтор строителям на следующий блок, готового строителя нет — отказ. Газ разрешения
//! не теряется, когда обмен после него не вошёл и продажа повторилась.
//! Кто вызывает: cargo test. От чего зависит: tests/{private_buy_common, private_sell_common}. Настройки: числа сцены.

mod private_buy_common;
mod private_sell_common;

use std::sync::atomic::{AtomicU8, Ordering};

use alloy_primitives::Address;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{TradeRequest, TxOutcome};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::{path, sale};
use arb::venues::bsc_dex::exec::{swap_send::send_approvals, txs::Env};
use arb::venues::bsc_dex::wallet::nonce::Nonces;
use private_buy_common::{Fate, Wire, builders_on, builders_set, posts, posts_until, raw_of, set};
use private_sell_common::{attempt, exit, turn};

/// Одно разрешение так, как его шлёт обмен (exec/swap_send.rs).
async fn approve(env: &Env, nonces: &Nonces) -> Result<Option<Decimal>, Box<GatewayError>> {
    let slot = nonces.acquire(&env.ctx).await.map_err(Box::new)?;
    let list = [(Address::repeat_byte(0x42), vec![0x09, 0x5e, 0xa7, 0xb3].into())];
    send_approvals(env, &slot, &list).await.map_err(Box::new)
}

/// Разные целевые блоки по порядку и сколько отправок было мимо строителей.
fn seen(w: &Wire) -> (Vec<String>, usize) {
    let all = w.posts.lock().unwrap();
    let mut blocks: Vec<String> = all.iter().filter_map(|(_, b)| Some(b["params"][0]["blockNumber"].as_str()?.to_string())).collect();
    blocks.sort_unstable();
    blocks.dedup();
    (blocks, all.iter().filter(|(id, _)| id == "ethereum_public").count())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_approval_goes_only_to_the_builders() {
    let (w, env, nonces) = builders_on("approve730-in").await;
    let gas = approve(&env, &nonces).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert!(gas.is_some_and(|g| g > Decimal::ZERO), "{gas:?}");
    let sent = posts(&w, 5).await;
    assert!(!sent.contains_key("ethereum_public"), "{sent:?}");
    assert!(sent.values().all(|b| b["method"] == "eth_sendBundle" && raw_of(b).contains("095ea7b3")), "{sent:?}");
    assert!(nonces.not_halted(&env.ctx).is_ok());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missed_approval_is_repeated_and_never_leaves_openly() {
    let (w, env, nonces) = builders_on("approve730-miss").await;
    set(&env.ctx, "send.sell_misses_max", Scope::Venue("eth_dex".into()), json!(2)).await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let e = approve(&env, &nonces).await.expect_err("не вошло ни разу");
    assert_eq!(e.code, ErrorCode::TxNotIncluded, "{}", e.message);
    assert_eq!((posts_until(&w, 10).await.len(), seen(&w).0.len(), seen(&w).1), (10, 2, 0), "две попытки в два разных блока");
    assert!(nonces.not_halted(&env.ctx).is_ok(), "nonce свободен, очередь не стоит");

    // Вошло со второй попытки — обмен идёт дальше.
    let (w, env, nonces) = builders_on("approve730-second").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    turn(&w, 10, Fate::Included);
    let gas = approve(&env, &nonces).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert!(gas.is_some(), "разрешение в блоке");
    assert_eq!(seen(&w).1, 0);
}

/// Разрешение продажи сделки — одна попытка: повторяет сама продажа, со свежей ценой и отдав место в очереди.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_approval_of_a_sale_is_repeated_by_the_sale() {
    let (w, env, nonces) = builders_on("approve730-sale").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let run = |_: TradeRequest| async { approve(&env, &nonces).await.map_err(|e| *e) };
    let e = path::trade(&env.ctx, exit(&env, "д730а"), run).await.expect_err("не вошло");
    let tx = e.tx.as_ref().expect("факт разрешения");
    assert_eq!((e.code, tx.outcome, tx.cancel_hash), (ErrorCode::TxNotIncluded, TxOutcome::NotIncluded, None), "{}", e.message);
    assert_eq!(posts(&w, 5).await.len(), 5, "второй попытки здесь нет");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_ready_builder_nothing_is_signed() {
    let (w, env, nonces) = builders_on("approve730-none").await;
    builders_set(&env.ctx, "channel.enabled", false).await;
    let e = approve(&env, &nonces).await.expect_err("отправлять некому");
    assert_eq!((e.code, e.tx.is_none()), (ErrorCode::NotApplicable, true), "{}", e.message);
    assert!(e.message.contains("Каналы отправки"), "{}", e.message);
    assert!(posts_until(&w, 0).await.is_empty(), "открытым каналом разрешение не ушло");
}

/// Разрешение вошло, обмен — нет, продажа повторилась и вошла: газ разрешения — в её затратах. Не вошла ни разу — уходит ядру с возвратом.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn approval_gas_survives_a_missed_swap() {
    let paid = Decimal::new(12, 5);
    let (w, env, nonces) = builders_on("approve730-gas").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let n = AtomicU8::new(0);
    let once = |req: TradeRequest| async {
        let i = n.fetch_add(1, Ordering::SeqCst) + 1;
        if i == 2 {
            turn(&w, 10, Fate::Included);
        }
        attempt(&env, &nonces, req, i).await.map_err(|e| if i == 1 { e.with_approve_gas(Some(paid)) } else { e })
    };
    let done = sale::repeat(&env, exit(&env, "д730б"), once).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!((done.chain.unwrap().approve_gas_bnb, n.load(Ordering::SeqCst)), (Some(paid), 2));

    let (w, env, nonces) = builders_on("approve730-gas-back").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let n = AtomicU8::new(0);
    let once = |req: TradeRequest| async {
        let i = n.fetch_add(1, Ordering::SeqCst) + 1;
        attempt(&env, &nonces, req, i).await.map_err(|e| if i < 3 { e.with_approve_gas(Some(paid)) } else { e })
    };
    let e = sale::repeat(&env, exit(&env, "д730в"), once).await.expect_err("не вошла ни разу");
    assert_eq!((e.code, e.approve_gas()), (ErrorCode::QueueHalted, Some(paid + paid)), "{}", e.message);
}
