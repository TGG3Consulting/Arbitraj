//! Файл: tests/private_sell_670.rs
//! Что проверяет: решение 670 — закрытая продажа сделки в Ethereum (closed/sale.rs):
//! - не вошла — новая попытка на следующий блок, пока сборка не откажет (цена хуже допустимой); ни отмены, ни открытого канала; место в
//!   очереди кошелька между попытками свободно — чужая продажа проходит; после порога блоков — событие владельцу;
//! - вошла со второй попытки — обычный результат, счёт невходов с нуля;
//! - перестройка цепи вернула первую попытку — исход неизвестен с её данными, второй продажи нет;
//! - готового строителя нет — ничего не подписано, продажа возвращается ядру ждать, а покупка отклоняется.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/{private_buy_common, private_sell_common}. Настройки: числа сцены.

mod private_buy_common;
mod private_sell_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};
use std::time::Duration;

use alloy_primitives::{hex, keccak256};
use serde_json::json;

use arb::core::types::{Side, TradeRequest, TxOutcome};
use arb::gateway::closed_sale::{self, Why};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::sale;
use private_buy_common::{Fate, NONCE, Wire, builders_on, builders_set, posts, posts_until, raw_of, set, swap, swap_of};
use private_sell_common::{attempt, events, exit, said};

/// Целевые блоки бандлов по порядку без повторов.
fn blocks(w: &Wire) -> Vec<u64> {
    let mut all = Vec::new();
    for (_, b) in w.posts.lock().unwrap().iter().filter(|(_, b)| raw_of(b).contains("dead70")) {
        let n = u64::from_str_radix(b["params"][0]["blockNumber"].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
        if all.last() != Some(&n) {
            all.push(n);
        }
    }
    all
}

/// Судьба транзакций меняется, когда ушло `n` отправок; до этого строители думают — слежение увидит уже новую.
fn turn(w: &Arc<Wire>, n: usize, fate: Fate) {
    w.delay_ms.store(300, Ordering::SeqCst);
    let w = w.clone();
    tokio::spawn(async move {
        posts_until(&w, n).await;
        *w.fate.lock().unwrap() = fate;
    });
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missed_sale_goes_out_again_every_block_until_the_price_is_worse() {
    let (w, env, nonces) = builders_on("sell670-repeat").await;
    let mut out = events(&env);
    set(&env.ctx, "send.sell_miss_notice_blocks", Scope::Venue("eth_dex".into()), json!(3)).await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let n = AtomicU8::new(0);
    let once = |req: TradeRequest| async {
        let i = n.fetch_add(1, Ordering::SeqCst) + 1;
        if i > 7 {
            return Err(env.ctx.err(ErrorCode::QuoteMismatch, "цена хуже допустимой"));
        }
        attempt(&env, &nonces, req, i).await
    };
    // Другая продажа того же кошелька встаёт между попытками, а не ждёт конца повторов.
    let other = async {
        posts_until(&w, 5).await;
        let done = swap_of(&env, &nonces, Side::Sell, 0x99).await.unwrap_or_else(|e| panic!("{}", e.message));
        (done.chain.outcome, n.load(Ordering::SeqCst))
    };
    let (res, (outcome, at)) = tokio::join!(sale::repeat(&env, exit(&env, "д670а"), once), other);
    assert_eq!(res.err().map(|e| e.code), Some(ErrorCode::QuoteMismatch), "цена хуже — ошибка уходит ядру");
    assert_eq!(outcome, TxOutcome::NotIncluded);
    assert!(at < 7, "чужая продажа ждала попыток: {at}");
    assert_eq!(n.load(Ordering::SeqCst), 8);

    let sent = posts(&w, 7 * 5 + 5).await;
    assert!(!sent.contains_key("ethereum_public"));
    let blocks = blocks(&w);
    assert!(blocks.len() == 7 && blocks.windows(2).all(|p| p[0] < p[1]), "каждая попытка — новый блок: {blocks:?}");
    assert!(nonces.not_halted(&env.ctx).is_ok());
    assert!(closed_sale::last("д670а") >= 7, "счёт блоков переживает возврат в ядро");
    let told = said(&mut out, "send.sell_missed", Duration::from_millis(300)).await;
    assert!((1..=7).contains(&told.len()), "{told:?}");
    assert!(told[0].contains("д670а") && told[0].contains("попыток"), "{}", told[0]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sale_included_by_a_later_attempt_is_an_ordinary_result() {
    let (w, env, nonces) = builders_on("sell670-second").await;
    let mut out = events(&env);
    set(&env.ctx, "send.sell_miss_notice_blocks", Scope::Venue("eth_dex".into()), json!(1000)).await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let n = AtomicU8::new(0);
    let once = |req: TradeRequest| async {
        let i = n.fetch_add(1, Ordering::SeqCst) + 1;
        if i == 2 {
            turn(&w, 10, Fate::Included);
        }
        attempt(&env, &nonces, req, i).await
    };
    let done = sale::repeat(&env, exit(&env, "д670б"), once).await.unwrap_or_else(|e| panic!("{}", e.message));
    let chain = done.chain.unwrap();
    assert_eq!((chain.outcome, chain.nonce, chain.cancel_hash), (TxOutcome::Included, NONCE, None));
    assert_eq!(posts_until(&w, 10).await.len(), 10);
    assert_eq!((n.load(Ordering::SeqCst), closed_sale::last("д670б")), (2, 0));
    assert!(said(&mut out, "send.sell_missed", Duration::from_millis(300)).await.is_empty(), "до порога — только журнал");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn an_earlier_attempt_that_landed_after_a_reorg_is_the_sale() {
    let (w, env, nonces) = builders_on("sell670-reorg").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let n = AtomicU8::new(0);
    let once = |req: TradeRequest| async {
        let i = n.fetch_add(1, Ordering::SeqCst) + 1;
        if i == 2 {
            turn(&w, 10, Fate::First);
        }
        attempt(&env, &nonces, req, i).await
    };
    let e = sale::repeat(&env, exit(&env, "д670в"), once).await.err().expect("исход — у прежней попытки");
    let first = keccak256(hex::decode(raw_of(&w.posts.lock().unwrap()[0].1)).unwrap());
    assert_eq!((e.code, e.tx.as_ref().map(|t| t.hash)), (ErrorCode::OutcomeUnknown, Some(first)), "{}", e.message);
    assert_eq!(e.pending.as_ref().and_then(|p| p.venue_ref.clone()), Some(first.to_string()));
    assert_eq!((n.load(Ordering::SeqCst), w.posts.lock().unwrap().len()), (2, 10), "третьей продажи нет");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn without_a_ready_builder_the_sale_waits_and_the_purchase_is_refused() {
    let (w, env, nonces) = builders_on("sell670-none").await;
    // Все выключены человеком; все закрыты для продаж защитой.
    for name in ["channel.enabled", "channel.off_for_sells"] {
        builders_set(&env.ctx, name, name != "channel.enabled").await;
        let once = |req: TradeRequest| attempt(&env, &nonces, req, 1);
        let e = sale::repeat(&env, exit(&env, "д670г"), once).await.err().expect("отправлять некому");
        assert_eq!((e.code, e.tx.is_none()), (ErrorCode::QueueHalted, true), "{}", e.message);
        assert!(e.message.contains("Каналы отправки"), "{}", e.message);
        assert_eq!(closed_sale::take("д670г"), Some(Why::NoBuilder));
        builders_set(&env.ctx, "channel.enabled", true).await;
    }
    // Покупку закрывает своя отметка.
    builders_set(&env.ctx, "channel.off_for_buys", true).await;
    let e = swap(&env, &nonces, Side::Buy).await.err().expect("покупать некому");
    assert_eq!(e.code, ErrorCode::NotApplicable, "{}", e.message);
    assert!(posts(&w, 0).await.is_empty(), "не подписано и не отправлено ничего");
    assert!(nonces.not_halted(&env.ctx).is_ok());
}
