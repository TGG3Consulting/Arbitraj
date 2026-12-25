//! Файл: tests/private_sell_reorg_670.rs
//! Что проверяет: решение 670 — прежняя попытка закрытой продажи вошла после перестройки цепи, второй продажи нет:
//! - nonce новой попытки тот же — она видит его занятым, квитанции до подписи не спрашиваются;
//! - nonce между попытками заняла другая операция кошелька — новая попытка с большим nonce до подписи находит прежнюю;
//! - прежние не вошли — новая уходит со своим nonce; вошедшая уже засчитана сделке — продажа остатка её не находит;
//! - nonce заняла попытка другой сделки, а человек просит монету — она у него, бот не продаёт.
//!
//! Исход — «неизвестен» с данными вошедшей попытки: по ним ядро засчитает продажу. Кто вызывает: cargo test. От чего зависит:
//! tests/{private_buy_common, private_sell_common}. Настройки: числа сцены.

mod private_buy_common;
mod private_sell_common;

use std::sync::atomic::{AtomicU8, Ordering};

use alloy_primitives::{B256, hex, keccak256};

use arb::core::op_error::OpError;
use arb::core::risk_count;
use arb::core::types::TradeRequest;
use arb::gateway::closed_past;
use arb::gateway::closed_sale::{self, Why};
use arb::gateway::errors::{ErrorCode, GatewayError};
use arb::venues::bsc_dex::closed::sale;
use private_buy_common::{Fate, NONCE, Wire, builders_on, posts_until, raw_of};
use private_sell_common::{attempt, exit, turn};

/// Хеш первой отправленной попытки.
fn first(w: &Wire) -> B256 {
    keccak256(hex::decode(raw_of(&w.posts.lock().unwrap()[0].1)).unwrap())
}

/// Исход — у попытки `hash`: её факт и её «чем найти».
fn is_of(e: &GatewayError, hash: B256) {
    assert_eq!((e.code, e.tx.as_ref().map(|t| t.hash)), (ErrorCode::OutcomeUnknown, Some(hash)), "{}", e.message);
    assert_eq!(e.pending.as_ref().and_then(|p| p.venue_ref.clone()), Some(hash.to_string()));
}

fn receipts(w: &Wire) -> usize {
    w.calls.lock().unwrap().iter().filter(|m| *m == "eth_getTransactionReceipt").count()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_same_nonce_shows_the_earlier_attempt() {
    let (w, env, nonces) = builders_on("reorg670-same").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let n = AtomicU8::new(0);
    let once = |req: TradeRequest| async {
        let i = n.fetch_add(1, Ordering::SeqCst) + 1;
        if i == 2 {
            turn(&w, 10, Fate::First);
        }
        attempt(&env, &nonces, req, i).await
    };
    let e = sale::repeat(&env, exit(&env, "д670в"), once).await.expect_err("исход — у прежней попытки");
    is_of(&e, first(&w));
    assert_eq!((n.load(Ordering::SeqCst), w.posts.lock().unwrap().len()), (2, 10), "третьей продажи нет");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_later_nonce_looks_for_the_earlier_attempt_before_signing() {
    let (w, env, nonces) = builders_on("reorg670-later").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let n = AtomicU8::new(0);
    let once = |req: TradeRequest| async {
        let i = n.fetch_add(1, Ordering::SeqCst) + 1;
        if i == 2 {
            // Nonce первой попытки заняла другая операция кошелька; затем цепь перестроили, и в неё вошла первая попытка.
            nonces.queue_ref().consumed(NONCE + 1);
            *w.fate.lock().unwrap() = Fate::First;
        }
        attempt(&env, &nonces, req, i).await
    };
    let e = sale::repeat(&env, exit(&env, "д670ж"), once).await.expect_err("исход — у прежней попытки");
    is_of(&e, first(&w));
    assert_eq!((n.load(Ordering::SeqCst), posts_until(&w, 5).await.len()), (2, 5), "вторая не подписана и не отправлена");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_attempt_that_did_not_land_does_not_stop_the_next_one() {
    let (w, env, nonces) = builders_on("reorg670-none").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let req = exit(&env, "д670з");
    let once = |tag: u8| attempt(&env, &nonces, req.clone(), tag);
    assert!(once(1).await.is_err());
    // Nonce прежний — до подписи квитанций не спрашивают.
    let was = receipts(&w);
    sale::earlier(&env.ctx, &req, NONCE).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(receipts(&w), was);
    // Больший — одна на прежнюю попытку; её нет — новая уходит.
    sale::earlier(&env.ctx, &req, NONCE + 1).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(receipts(&w), was + 1);
    nonces.queue_ref().consumed(NONCE + 1);
    let e = once(2).await.expect_err("не вошла");
    assert_eq!((e.code, e.tx.map(|t| t.nonce)), (ErrorCode::TxNotIncluded, Some(NONCE + 1)));
    assert_eq!(posts_until(&w, 10).await.len(), 10);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_counted_attempt_is_not_found_by_the_sale_of_the_rest() {
    let (w, env, nonces) = builders_on("reorg670-rest").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let req = exit(&env, "д670и");
    assert!(attempt(&env, &nonces, req.clone(), 1).await.is_err());
    *w.fate.lock().unwrap() = Fate::First;
    let e = sale::earlier(&env.ctx, &req, NONCE + 1).await.expect_err("прежняя вошла");
    is_of(&e, first(&w));
    // Ядро засчитало её (core/fills.rs trade) — остаток продаётся как обычно.
    closed_past::settled("д670и", first(&w));
    sale::earlier(&env.ctx, &req, NONCE + 1).await.unwrap_or_else(|e| panic!("{}", e.message));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_human_gets_the_coin_when_another_deal_took_the_nonce() {
    let (w, env, nonces) = builders_on("reorg670-other").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    assert!(attempt(&env, &nonces, exit(&env, "д670к"), 1).await.is_err());
    // Попытка другой сделки с тем же nonce; пока она в полёте, вошла первая.
    turn(&w, 10, Fate::First);
    let n = AtomicU8::new(0);
    let once = |req: TradeRequest| async {
        n.fetch_add(1, Ordering::SeqCst);
        attempt(&env, &nonces, req, 2).await
    };
    let human = async {
        posts_until(&w, 6).await;
        closed_sale::ask("д670л", "Т")
    };
    let (res, asked) = tokio::join!(sale::repeat(&env, exit(&env, "д670л"), once), human);
    assert!(asked, "попытка в полёте — просьба принята");
    let e = res.expect_err("монета у человека");
    assert_eq!((e.code, n.load(Ordering::SeqCst)), (ErrorCode::QueueHalted, 1), "{}", e.message);
    // Решение 671: с фактом попытки, но в полёте ничего нет, и ошибкой площадки это не считается.
    assert_eq!(e.tx.as_ref().and_then(|t| t.cancel_hash), Some(first(&w)));
    assert!(!OpError::from(&e).sent && !risk_count::counts(&e));
    assert_eq!((closed_sale::take("д670л"), closed_sale::idle("д670л")), (Some(Why::Missed), Some("Т".into())));
}
