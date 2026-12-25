//! Файл: tests/private_sell_670.rs
//! Что проверяет: решение 670 — закрытая продажа сделки в Ethereum (closed/sale.rs):
//! - не вошла — новая попытка на следующий блок, и так send.sell_misses_max раз подряд, затем продажа возвращается ядру; ни отмены, ни
//!   открытого канала; место в очереди кошелька между попытками свободно — чужая продажа проходит;
//! - человек просит монету — следующая попытка не уходит; вошла со второй попытки — обычный результат;
//! - готового строителя нет — ничего не подписано, продажа возвращается ядру ждать, а покупка отклоняется.
//!
//! Перестройка цепи — tests/private_sell_reorg_670.rs. Кто вызывает: cargo test. От чего зависит: tests/{private_buy_common,
//! private_sell_common}. Настройки: числа сцены.

mod private_buy_common;
mod private_sell_common;

use std::sync::atomic::{AtomicU8, Ordering};

use serde_json::json;

use arb::core::types::{Side, TradeRequest, TxOutcome};
use arb::gateway::closed_past;
use arb::gateway::closed_sale::{self, Why};
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::closed::sale;
use private_buy_common::{Fate, NONCE, Wire, builders_on, builders_set, posts, posts_until, raw_of, set, swap, swap_of};
use private_sell_common::{attempt, exit, turn};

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

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_missed_sale_goes_out_every_block_and_returns_to_the_core() {
    let (w, env, nonces) = builders_on("sell670-repeat").await;
    set(&env.ctx, "send.sell_misses_max", Scope::Venue("eth_dex".into()), json!(5)).await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let n = AtomicU8::new(0);
    let once = |req: TradeRequest| async {
        let i = n.fetch_add(1, Ordering::SeqCst) + 1;
        attempt(&env, &nonces, req, i).await
    };
    // Другая продажа того же кошелька встаёт между попытками, а не ждёт конца повторов.
    let other = async {
        posts_until(&w, 5).await;
        let done = swap_of(&env, &nonces, Side::Sell, 0x99).await.unwrap_or_else(|e| panic!("{}", e.message));
        (done.chain.outcome, n.load(Ordering::SeqCst))
    };
    let (res, (outcome, at)) = tokio::join!(sale::repeat(&env, exit(&env, "д670а"), once), other);
    let e = res.err().expect("не вошла ни разу");
    assert_eq!((e.code, e.tx.is_none()), (ErrorCode::QueueHalted, true), "{}", e.message);
    assert_eq!((closed_sale::take("д670а"), n.load(Ordering::SeqCst)), (Some(Why::Missed), 5));
    assert_eq!(outcome, TxOutcome::NotIncluded);
    assert!(at < 5, "чужая продажа ждала попыток: {at}");

    let sent = posts(&w, 5 * 5 + 5).await;
    assert!(!sent.contains_key("ethereum_public"));
    let blocks = blocks(&w);
    assert!(blocks.len() == 5 && blocks.windows(2).all(|p| p[0] < p[1]), "каждая попытка — новый блок: {blocks:?}");
    assert!(nonces.not_halted(&env.ctx).is_ok());
    // Счёт — у сделки, а не у вызова: ядру есть что сказать человеку. Прежние попытки помнятся до окончательных блоков.
    let n = closed_sale::due("д670а", 5).expect("пять блоков прошло");
    assert!(n.tries == 5 && n.blocks >= 5, "{n:?}");
    assert_eq!(closed_past::past("д670а").len(), 5);
}

/// Не задана — три раза. Цена стала хуже — ошибка уходит ядру сразу, как у любой продажи.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn three_misses_by_default_and_a_worse_price_at_once() {
    let (w, env, nonces) = builders_on("sell670-default").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let n = AtomicU8::new(0);
    let once = |req: TradeRequest| async {
        let i = n.fetch_add(1, Ordering::SeqCst) + 1;
        if i > 4 {
            return Err(env.ctx.err(ErrorCode::QuoteMismatch, "цена хуже допустимой"));
        }
        attempt(&env, &nonces, req, i).await
    };
    let e = sale::repeat(&env, exit(&env, "д670д"), &once).await.err().unwrap();
    assert_eq!((e.code, n.load(Ordering::SeqCst)), (ErrorCode::QueueHalted, 3));
    let e = sale::repeat(&env, exit(&env, "д670д"), &once).await.err().unwrap();
    assert_eq!((e.code, n.load(Ordering::SeqCst)), (ErrorCode::QuoteMismatch, 5), "{}", e.message);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_human_gets_the_coin_after_the_attempt_in_flight() {
    let (w, env, nonces) = builders_on("sell670-ask").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    let n = AtomicU8::new(0);
    let once = |req: TradeRequest| async {
        let i = n.fetch_add(1, Ordering::SeqCst) + 1;
        attempt(&env, &nonces, req, i).await
    };
    assert!(!closed_sale::ask("д670е", "Т"), "продажа ещё не идёт");
    let human = async {
        posts_until(&w, 1).await;
        closed_sale::ask("д670е", "Т")
    };
    let (res, asked) = tokio::join!(sale::repeat(&env, exit(&env, "д670е"), once), human);
    assert!(asked, "попытка в полёте — просьба принята");
    assert_eq!(res.err().map(|e| e.code), Some(ErrorCode::QueueHalted));
    assert_eq!((n.load(Ordering::SeqCst), posts(&w, 5).await.len()), (1, 5), "второй попытки нет");
    assert_eq!((closed_sale::take("д670е"), closed_sale::idle("д670е")), (Some(Why::Missed), Some("Т".into())));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_sale_included_by_a_later_attempt_is_an_ordinary_result() {
    let (w, env, nonces) = builders_on("sell670-second").await;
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
    assert_eq!((posts_until(&w, 10).await.len(), n.load(Ordering::SeqCst)), (10, 2));
    assert!(closed_past::past("д670б").is_empty(), "продано — запись сделки убрана");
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
