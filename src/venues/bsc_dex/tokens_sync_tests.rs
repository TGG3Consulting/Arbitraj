//! Файл: venues/bsc_dex/tokens_sync_tests.rs (модуль tokens_sync::tests, только тесты)
//! Что делает: решение 669 — дозасев токенов вселенной (tokens_sync.rs):
//! - нового нет — ни замка записи, ни копии: замки чтения держит тест, список и привязка расчётной монеты те же;
//! - сменился список рынка или якорь — порядок «рынок, якорь, свои», usdt() вселенной отдаёт контракт рынка, привязка стёрта;
//! - рынок подписался на те же монеты — список вселенной и привязка прежние;
//! - decimals рынка доходят, даже если список рынка не менялся; список вселенной при этом не трогается;
//! - монеты, увиденные вселенной во время дозасева, не теряются; имя, данное ими монете рынка, дозасев возвращает.
//!
//! Монеты, кроме USDT, — условные адреса. Кто вызывает: cargo test --lib. От чего зависит: settings_epoch.rs (tests::ctx).

use std::sync::mpsc;
use std::time::Duration;

use alloy_primitives::address;
use serde_json::json;

use super::super::ctx::Ctx;
use super::super::settings_epoch::tests::ctx;
use super::*;
use crate::core::types::Asset;
use crate::settings::scope::Scope;

const USDT: Address = address!("0x55d398326f99059ff775485246999027b3197955");

fn at(n: u8) -> Address {
    Address::repeat_byte(n)
}

fn coin(ticker: &str, a: Address) -> Asset {
    Asset { chain: None, ticker: ticker.into(), contract: Some(a) }
}

fn bare(a: Address) -> Asset {
    coin(&format!("{a:#x}"), a)
}

fn list(t: &Tokens) -> Vec<(String, Address)> {
    t.all().into_iter().map(|x| (x.ticker, x.address)).collect()
}

fn named(rows: &[(&str, Address)]) -> Vec<(String, Address)> {
    rows.iter().map(|(t, a)| (t.to_string(), *a)).collect()
}

/// Ссылка на список вселенной: та же — список не строился заново.
fn book(t: &Tokens) -> Arc<Book> {
    t.list.read().unwrap().tokens.clone()
}

fn bound(t: &Tokens) -> Option<Address> {
    t.list.read().unwrap().quote.map(|x| x.2)
}

/// Рынок (USDT, A), вселенная с якорем X и своей монетой B; расчётная монета найдена.
async fn scene(name: &str) -> (Ctx, Tokens, Tokens, [Asset; 1]) {
    let c = ctx(name).await;
    c.settings.set("venue.quote_asset", Scope::Venue("bsc_dex".into()), Some(json!("USDT")), "тест").await.unwrap();
    let (market, extra) = (Tokens::default(), [coin("X", at(9))]);
    market.set(&[coin("USDT", USDT), coin("A", at(1))]);
    market.remember_decimals(USDT, 18);
    let t = Tokens::universe(Some(&market), &extra);
    t.learn(&[coin("B", at(2))]);
    assert_eq!(t.usdt(&c).unwrap(), USDT);
    (c, market, t, extra)
}

#[tokio::test]
async fn nothing_new_takes_no_write_lock_and_keeps_the_list() {
    let (_, market, t, extra) = scene("sync-669-same").await;
    let was = book(&t);
    let (tx, rx) = mpsc::channel();
    // Замок записи любой из карт ждал бы этих чтений.
    let held = (t.list.read().unwrap(), t.decimals.read().unwrap(), market.list.read().unwrap(), market.decimals.read().unwrap());
    let (m, u, e) = (market.clone(), t.clone(), extra.clone());
    let work = std::thread::spawn(move || {
        u.sync(Some(&m), &e);
        let _ = tx.send(());
    });
    let done = rx.recv_timeout(Duration::from_secs(20));
    drop(held);
    work.join().unwrap();
    assert!(done.is_ok(), "дозасев без нового ждёт замка записи");
    assert!(Arc::ptr_eq(&was, &book(&t)), "список построен заново");
    assert_eq!(bound(&t), Some(USDT), "привязка стёрта без причины");
}

#[tokio::test]
async fn new_market_coins_come_first_and_the_quote_is_bound_again() {
    let (c, market, t, extra) = scene("sync-669-list").await;
    // Чужая монета с тикером USDT у вселенной — позже рыночной и контрактом расчётов не становится.
    t.learn(&[coin("USDT", at(3))]);
    market.set(&[coin("C", at(4)), coin("USDT", USDT), coin("B2", at(2))]);
    t.sync(Some(&market), &extra);
    let want = [("C", at(4)), ("USDT", USDT), ("B2", at(2)), ("X", at(9)), ("A", at(1)), ("USDT", at(3))];
    assert_eq!(list(&t), named(&want));
    assert_eq!(bound(&t), None, "список сменился, а привязка прежняя");
    assert_eq!((t.usdt(&c).unwrap(), market.usdt(&c).unwrap()), (USDT, USDT));
    // Якорь сменился — новый сразу за рынком, прежний остаётся.
    t.sync(Some(&market), &[coin("Y", at(8))]);
    let want = [("C", at(4)), ("USDT", USDT), ("B2", at(2)), ("Y", at(8)), ("X", at(9)), ("A", at(1)), ("USDT", at(3))];
    assert_eq!((list(&t), bound(&t)), (named(&want), None));
}

#[tokio::test]
async fn the_same_market_coins_again_change_nothing() {
    let (_, market, t, extra) = scene("sync-669-again").await;
    let was = book(&t);
    market.set(&[coin("USDT", USDT), coin("A", at(1))]);
    t.sync(Some(&market), &extra);
    assert!(Arc::ptr_eq(&was, &book(&t)), "монеты рынка те же, а список построен заново");
    assert_eq!(bound(&t), Some(USDT));
}

#[tokio::test]
async fn market_decimals_arrive_without_a_new_list() {
    let (_, market, t, extra) = scene("sync-669-decimals").await;
    let was = book(&t);
    // Монеты нет в списке рынка: промежуточная или из пула.
    market.remember_decimals(at(7), 6);
    t.sync(Some(&market), &extra);
    assert_eq!((t.decimals_known(at(7)), t.decimals_known(USDT)), (Some(6), Some(18)));
    // Число записей то же, значение другое.
    market.remember_decimals(at(7), 8);
    t.sync(Some(&market), &extra);
    assert_eq!(t.decimals_known(at(7)), Some(8));
    assert!(Arc::ptr_eq(&was, &book(&t)) && bound(&t) == Some(USDT), "decimals тронули список");
}

#[tokio::test]
async fn coins_learned_during_a_sync_are_kept() {
    let (_, market, t, extra) = scene("sync-669-learn").await;
    let own = |n: u32| Address::from_word(alloy_primitives::U256::from(1_000 + n).into());
    let u = t.clone();
    let work = std::thread::spawn(move || (0..2_000).for_each(|n| u.learn(&[coin("своя", own(n))])));
    let mut turn = 0;
    while turn < 50 || !work.is_finished() {
        market.set(&[coin("USDT", USDT), coin(if turn % 2 == 0 { "A" } else { "A2" }, at(1))]);
        t.sync(Some(&market), &extra);
        turn += 1;
    }
    work.join().unwrap();
    assert!((0..2_000).all(|n| t.ticker_of(own(n)).is_some()), "увиденная монета потеряна");
    assert_eq!((t.all().len(), &list(&t)[0]), (4 + 2_000, &("USDT".to_string(), USDT)));
}

#[tokio::test]
async fn names_learned_later_do_not_stick_to_the_old_answer() {
    let (c, market, t, extra) = scene("sync-669-names").await;
    // У монеты рынка имени нет: узнанное действует до дозасева, рынок — главный.
    market.set(&[bare(at(1))]);
    t.sync(Some(&market), &extra);
    t.learn(&[coin("A", at(1))]);
    t.sync(Some(&market), &extra);
    assert_eq!(t.ticker_of(at(1)), Some(format!("{:#x}", at(1))));
    // Безымянная монета раньше найденной получила тикер расчётной — ответ, как и прежде, первый по порядку.
    let u = Tokens::universe(None, &[]);
    u.learn(&[bare(at(5)), coin("USDT", USDT)]);
    assert_eq!(u.usdt(&c).unwrap(), USDT);
    u.learn(&[coin("USDT", at(5))]);
    u.sync(None, &[]);
    assert_eq!(u.usdt(&c).unwrap(), at(5));
}
