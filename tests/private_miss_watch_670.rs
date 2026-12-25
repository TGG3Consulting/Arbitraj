//! Файл: tests/private_miss_watch_670.rs
//! Что проверяет: решение 670 — проверка невошедших закрытых транзакций одна на кошелёк (closed/watch_wallet.rs): сколько бы их ни было, на
//! голову один запрос nonce; квитанций нет, пока nonce свободен; занят — квитанция на каждую один раз; окончательный блок — не чаще раза
//! на голову, и на нём проверка кончается.
//! Кто вызывает: cargo test. От чего зависит: tests/private_buy_common. Настройки: числа сцены.

mod private_buy_common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use arb::core::types::{Side, TxOutcome};
use arb::venues::bsc_dex::wallet::closed_row;
use private_buy_common::{Fate, HEAD, Wire, builders_on, swap_of};

/// Сколько запросов каждого вида было за `wait`: (nonce, квитанции, окончательный блок).
async fn during(w: &Wire, wait: Duration) -> (usize, usize, usize) {
    w.calls.lock().unwrap().clear();
    tokio::time::sleep(wait).await;
    let calls = w.calls.lock().unwrap().clone();
    let count = |m: &str| calls.iter().filter(|c| *c == m).count();
    (count("eth_getTransactionCount"), count("eth_getTransactionReceipt"), count("finalized"))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn one_look_per_wallet_however_many_misses() {
    let (w, env, nonces) = builders_on("watch670").await;
    *w.fate.lock().unwrap() = Fate::Missed;
    for tag in 1..=8 {
        let done = swap_of(&env, &nonces, Side::Sell, tag).await.unwrap_or_else(|e| panic!("{}", e.message));
        assert_eq!(done.chain.outcome, TxOutcome::NotIncluded);
    }
    // Головы сцены — каждые 50 мс, взгляд — через 0,5 с после головы: не больше пяти за две секунды.
    let (nonce, receipts, last) = during(&w, Duration::from_secs(2)).await;
    assert!((1..=5).contains(&nonce), "восемь невходов, запросов nonce {nonce}");
    assert_eq!(receipts, 0, "nonce свободен — квитанции не нужны");
    assert!(last <= nonce + 1, "окончательный блок — не чаще раза на взгляд: {last}");

    // Nonce заняла чужая транзакция: по одной квитанции на невход, и больше их нет.
    *w.fate.lock().unwrap() = Fate::Foreign;
    let (_, first, _) = during(&w, Duration::from_millis(1500)).await;
    let (_, then, _) = during(&w, Duration::from_millis(1500)).await;
    assert_eq!((first, then), (8, 0));

    // Блоки окончательны: последний взгляд на каждую — и проверка кончена.
    w.finalized.store(HEAD + 10_000, Ordering::SeqCst);
    let (_, end, _) = during(&w, Duration::from_millis(2000)).await;
    assert_eq!(end, 8);
    assert_eq!(during(&w, Duration::from_millis(1200)).await, (0, 0, 0));
    assert!(closed_row::load(&env.ctx).await.is_some_and(|r| r.missed.is_empty()));
}
