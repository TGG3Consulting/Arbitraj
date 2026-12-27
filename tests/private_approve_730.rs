//! Файл: tests/private_approve_730.rs
//! Что делает: решение 730 — разрешение (approve) перед обменом в Ethereum уходит только строителям. Открытый канал сцены включён и
//! разрешённых к нему отправок не получает: под одним местом в очереди кошелька — одна попытка, повтор покупки и продажи берёт место заново,
//! готового строителя нет — отказ. Газ разрешения не теряется, когда попытка повторилась. Откат разрешения строителей не выключает.
//! Кто вызывает: cargo test. От чего зависит: tests/{private_buy_common, private_sell_common}. Настройки: числа сцены.

mod private_buy_common;
mod private_sell_common;

use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use alloy_primitives::Address;
use rust_decimal::Decimal;
use serde_json::json;

use arb::core::types::{Side, TradeRequest, TxOutcome};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::builders::ALL;
use arb::venues::bsc_dex::closed::{path, purpose::Purpose, sale, watch};
use arb::venues::bsc_dex::exec::{swap_send::send_approvals, txs::Env};
use arb::venues::bsc_dex::wallet::closed_row;
use arb::venues::bsc_dex::wallet::nonce::Nonces;
use arb::venues::bsc_dex::wallet::queue_store::Cancels;
use private_buy_common::{Fate, HEAD, Wire, builders_on, builders_set, posts, posts_until, raw_of, set};
use private_sell_common::{attempt, events, exit, said, turn};

/// Одно разрешение так, как его шлёт обмен (exec/swap_send.rs).
async fn approve(env: &Env, nonces: &Nonces) -> Result<Option<Decimal>, Box<GatewayError>> {
    let slot = nonces.acquire(&env.ctx).await.map_err(Box::new)?;
    let list = [(Address::repeat_byte(0x42), vec![0x09, 0x5e, 0xa7, 0xb3].into())];
    send_approvals(env, &slot, &list).await.map_err(Box::new)
}

/// Покупка сделки `deal`.
fn buy(env: &Env, deal: &str) -> TradeRequest {
    TradeRequest { side: Side::Buy, exit_position: false, ..exit(env, deal) }
}

/// Ждёт в журнале не меньше `n` записей об откате разрешения, до 5 с. Возвращает: сколько их.
async fn told(env: &Env, n: usize) -> usize {
    let mut got = 0;
    for _ in 0..250 {
        got = env.ctx.journal.list(1000, None).await.unwrap().iter().filter(|e| e.kind == "send.approve_reverted").count();
        if got >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    got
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

/// Само по себе (заранее, круг) разрешение отправляется один раз: место в очереди кошелька отдано, продажа выдаст своё.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missed_approval_is_sent_once_and_never_leaves_openly() {
    let (w, env, nonces) = builders_on("approve730-miss").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let e = approve(&env, &nonces).await.expect_err("не вошло");
    assert_eq!(e.code, ErrorCode::TxNotIncluded, "{}", e.message);
    assert_eq!((posts(&w, 5).await.len(), seen(&w)), (5, (vec![format!("{:#x}", HEAD + 1)], 0)), "одна попытка, один блок");
    assert!(nonces.not_halted(&env.ctx).is_ok() && !nonces.busy(), "nonce свободен, очередь отдана");
}

/// Покупка: разрешение не вошло — новая попытка целиком, а между попытками место в очереди кошелька у чужой продажи, которая его ждала.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_buy_repeats_its_approval_and_lets_another_sale_pass() {
    let paid = Decimal::new(12, 5);
    let (w, env, nonces) = builders_on("approve730-buy").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    turn(&w, 10, Fate::Included);
    let once = |req: TradeRequest| async {
        approve(&env, &nonces).await.map_err(|e| e.with_approve_gas(Some(paid)))?;
        attempt(&env, &nonces, req, 1).await
    };
    let other = async {
        posts_until(&w, 1).await;
        let slot = nonces.acquire(&env.ctx).await.unwrap_or_else(|e| panic!("{}", e.message));
        let sent = w.posts.lock().unwrap().len();
        drop(slot);
        sent
    };
    let (done, sent) = tokio::join!(sale::repeat(&env, buy(&env, "д730г"), once), other);
    assert_eq!(sent, 5, "чужая продажа прошла сразу после первой попытки");
    let done = done.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(done.chain.unwrap().approve_gas_bnb, Some(paid), "газ прежней попытки не потерян");
    assert_eq!((posts_until(&w, 15).await.len(), seen(&w).1), (15, 0), "два разрешения и обмен");
}

/// Предел попыток — send.sell_misses_max; невошедшая покупка (не разрешение) не повторяется.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_buy_stops_after_the_limit_and_its_swap_is_not_repeated() {
    let (w, env, nonces) = builders_on("approve730-limit").await;
    set(&env.ctx, "send.sell_misses_max", Scope::Venue("eth_dex".into()), json!(2)).await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let once = |req: TradeRequest| async {
        approve(&env, &nonces).await.map_err(|e| *e)?;
        attempt(&env, &nonces, req, 1).await
    };
    let e = sale::repeat(&env, buy(&env, "д730д"), once).await.expect_err("не вошло ни разу");
    assert_eq!(e.code, ErrorCode::TxNotIncluded, "{}", e.message);
    assert_eq!((posts(&w, 10).await.len(), seen(&w).0.len()), (5, 2), "две попытки в два разных блока");

    let (w, env, nonces) = builders_on("approve730-swap").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let e = sale::repeat(&env, buy(&env, "д730е"), |req| attempt(&env, &nonces, req, 1)).await.expect_err("покупка не вошла");
    assert_eq!(e.code, ErrorCode::TxNotIncluded, "{}", e.message);
    assert_eq!(posts(&w, 5).await.len(), 5, "покупка — одна попытка");
}

/// Откат разрешения не выключает строителя ни для чего — ни сразу, ни когда он выяснен после перезапуска (сделка не названа).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_reverted_approval_switches_no_builder_off() {
    let (w, env, nonces) = builders_on("approve730-revert").await;
    *w.fate.lock().unwrap() = Fate::Reverted;
    *w.extra.lock().unwrap() = "Titan (titanbuilder.xyz)".into();
    let mut out = events(&env);
    let e = approve(&env, &nonces).await.expect_err("откат");
    assert_eq!(e.code, ErrorCode::SwapReverted, "{}", e.message);
    assert_eq!(told(&env, 1).await, 1);

    let tx = e.tx.as_ref().expect("факт разрешения");
    let row = Cancels { closed: Some(HEAD + 1), ..Cancels::restart(None, tx.nonce, tx.hash) };
    let miss = closed_row::find(&row, tx.nonce, tx.hash).unwrap().0;
    assert!(miss.approval());
    assert!(!closed_row::Miss { deal: "круг".into(), ..miss.clone() }.approval(), "круг назван сделкой");
    let key = env.ctx.wallet().unwrap_or_else(|e| panic!("{}", e.message)).queue_key;
    watch::spawn(env.ctx.clone(), env.heads.clone(), env.stats.clone(), nonces.queue_ref(), key, miss);
    assert_eq!(told(&env, 2).await, 2);

    assert!(said(&mut out, "send.private_reverted", Duration::from_millis(300)).await.is_empty());
    for p in [Purpose::Buy, Purpose::Sell, Purpose::Cycle] {
        assert_eq!(ALL.iter().filter(|b| b.lane_for(&env.ctx, p).is_ok()).count(), 5, "{p:?}");
    }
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
