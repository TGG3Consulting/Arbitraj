//! Файл: tests/core_stop_end_621.rs
//! Что проверяет: решение 621 — чем кончается поиск монет, которые не придут (данные — tests/stop_621_common):
//! - биржа отменила вывод, когда хеш уже был: пока бот этого не видел, соседняя сделка на отправителе ведёт не больше своего
//!   количества; увидел (следующий круг) — монеты снова числятся за своей сделкой и соседу не достаются;
//! - получатель не ответил (нет связи) — отправителя не спрашиваем, поиск не кончается и после срока;
//! - вывод старше глубины истории площадок (90 дней): одно сообщение, вопросов больше нет; запись закрытой сделки снята, у
//!   остановленной держит кнопки, пока её не закроют.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/stop_621_common.

mod replay_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod stop_621_common;
mod usdt277_common;
mod usdt_return_common;

use arb::core::cash_transfer::clue::{DEPTH_DAYS, expired};
use arb::core::credit_apply::input;
use arb::core::credit_fact::CreditFact;
use arb::core::credit_split::split;
use arb::core::deal::{Deal, Step};
use arb::core::manual_own::stop_book::{place, watch};
use arb::core::manual_own::stop_end::says_no;
use arb::core::remain_others::{Own, on_account, own_qty};
use arb::core::types::ManualAction;
use arb::gateway::errors::ErrorCode;
use chrono::Utc;
use replay_587_common::shop::Status;
use rust_decimal::Decimal;
use stop_621_common::{Case, d, stuck, tape};
use usdt_return_common::{dir, entries};
use usdt277_common::v;

/// Доля соседней сделки, ждущей зачисления 10 CAKE на BingX, при таком балансе счёта.
fn share(c: &Case, other: &Deal, fact: &str) -> Decimal {
    let o = on_account(&c.core, other, &v("bingx"));
    split(&input(&c.core, other, d(fact), &o)).raw_of(&other.id).unwrap()
}

#[tokio::test]
async fn returned_coins_are_not_sold_by_the_neighbour() {
    let mut c = stuck(&dir("621refund"), "e1CAKE", tape(true)).await;
    c.stop().await;
    c.halt().await;
    assert!(c.rows().await[0].clue.tx.is_some(), "хеш уже был");
    let mut other = c.deal();
    (other.id, other.transit_to) = ("e1otherCAKE".into(), None);
    let own = other.qty;
    // На счёте 9.5 соседа (биржа удержала 0.5) и вернувшиеся 10, отказа бот ещё не видел.
    let o = on_account(&c.core, &other, &v("bingx"));
    assert_eq!(own_qty(own, d("19.5"), &o), Own::Qty(own), "подтверждённое количество — своё");
    other.credit = Some(Box::new(CreditFact {
        venue: v("bingx"),
        record: own,
        outsider: None,
        outsider_at: None,
        share: None,
        basis: None,
        at: Utc::now(),
        rest: None,
        reread: None,
    }));
    assert_eq!(share(&c, &other, "19.5"), own, "ждущая доли — не больше записи своего депозита");
    // Биржа называет отказ — следующий круг это видит, хотя хеш уже был.
    *c.cex.tape.status.lock().unwrap() = Status::Rejected;
    c.search("перевода не было").await;
    let x = c.deal();
    assert_eq!((x.step, x.at.clone(), x.transit_to.clone(), place(c.id)), (Step::Halted, v("bingx"), None, None));
    assert_eq!(on_account(&c.core, &other, &v("bingx")).qty, d("10"));
    assert_eq!(share(&c, &other, "19.5"), d("9.5"), "вернувшиеся монеты — своей сделки");
    assert_eq!(c.asked(), (0, 1));
}

/// Вывод ушёл `days` дней назад.
async fn age(c: &Case, days: i64) {
    let mut x = c.rows().await.remove(0);
    x.at = Utc::now() - chrono::Duration::days(days);
    watch(x);
}

/// Ещё несколько кругов: сообщение по-прежнему одно.
async fn told_once(c: &Case) {
    c.rounds().await;
    assert_eq!(entries(&c.journal, "core.transfer_stop", "бот их больше не ищет").await.len(), 1);
}

#[tokio::test]
async fn search_for_a_closed_deal_ends_with_one_message() {
    let mut c = stuck(&dir("621never"), "e2CAKE", tape(true)).await;
    c.stop().await;
    c.halt().await;
    c.press(ManualAction::SoldManually { deal_id: c.id.into(), usdt: "50".into(), at: Some(v("bsc_dex")), cur: None }).await.unwrap();
    age(&c, DEPTH_DAYS - 1).await;
    c.rounds().await;
    assert_eq!((c.rows().await.len(), place(c.id)), (1, Some(v("bsc_dex"))), "срок не вышел — ищем");
    age(&c, DEPTH_DAYS).await;
    c.search("бот их больше не ищет").await;
    told_once(&c).await;
    assert!(c.rows().await.is_empty() && place(c.id).is_none());
    assert_eq!((c.deal().proceeds, c.asked()), (d("50"), (0, 1)));
}

#[tokio::test]
async fn halted_deal_keeps_its_buttons_closed_after_the_deadline() {
    let mut c = stuck(&dir("621held"), "e3CAKE", tape(true)).await;
    c.stop().await;
    c.halt().await;
    age(&c, DEPTH_DAYS).await;
    c.search("бот их больше не ищет").await;
    told_once(&c).await;
    let why = c.closed("sell_now").unwrap();
    assert!(why.contains("больше не ищет") && why.contains("с суммой 0") && !why.contains("в пути"), "{why}");
    assert!(c.rows().await[0].quiet);
    // Не нашли — закрывает ввод 0.
    c.press(ManualAction::SoldManually { deal_id: c.id.into(), usdt: "0".into(), at: Some(v("bsc_dex")), cur: None }).await.unwrap();
    assert_eq!((c.deal().step, c.deal().proceeds), (Step::Closed, Decimal::ZERO));
    told_once(&c).await;
    assert!(c.rows().await.is_empty() && place(c.id).is_none(), "закрыта — запись снята молча");
}

#[test]
fn one_deadline() {
    let ago = |n: i64| Utc::now() - chrono::Duration::days(n);
    assert!(!expired(ago(DEPTH_DAYS - 1)) && expired(ago(DEPTH_DAYS)));
}

#[tokio::test]
async fn sender_is_asked_only_after_the_recipient_says_no() {
    let mut c = stuck(&dir("621deaf"), "e4CAKE", tape(true)).await;
    c.stop().await;
    c.halt().await;
    *c.cex.tape.status.lock().unwrap() = Status::Rejected;
    c.recipient(Status::Down).await;
    c.rounds().await;
    let x = c.deal();
    assert_eq!((x.at.clone(), x.transit_to.clone(), place(c.id)), (v("bingx"), Some(v("bsc_dex")), Some(v("bsc_dex"))), "получатель не ответил");
    c.recipient(Status::Absent).await;
    c.search("перевода не было").await;
    assert_eq!((c.deal().transit_to, place(c.id)), (None, None));
}

#[tokio::test]
async fn failure_does_not_end_the_search() {
    let mut c = stuck(&dir("621fail"), "e5CAKE", tape(true)).await;
    c.stop().await;
    c.halt().await;
    c.recipient(Status::Down).await;
    age(&c, DEPTH_DAYS).await;
    c.rounds().await;
    assert!(entries(&c.journal, "core.transfer_stop", "бот их больше не ищет").await.is_empty(), "связи не было");
    assert!(!c.rows().await[0].quiet);
    c.recipient(Status::Absent).await;
    c.search("бот их больше не ищет").await;
    told_once(&c).await;
}

#[test]
fn what_counts_as_no() {
    use ErrorCode as E;
    for hash in [true, false] {
        assert!(says_no(hash, None) && says_no(hash, Some(E::DepositNotCredited)));
        for e in [E::Unreachable, E::Timeout, E::SecretsLocked, E::VenueNotConnected, E::RateLimited, E::InvalidCredentials, E::NotConfigured] {
            assert!(!says_no(hash, Some(e)), "{e:?}");
        }
    }
    // Хеша нет: «вывода нет в истории» и «искать не умею» — ответ отправителя. С хешем это неразобранный ответ получателя.
    assert!(says_no(false, Some(E::BadResponse)) && says_no(false, Some(E::NotApplicable)));
    assert!(!says_no(true, Some(E::BadResponse)) && !says_no(true, Some(E::NotApplicable)));
}
