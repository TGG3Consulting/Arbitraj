//! Файл: tests/deal_closed_group_672.rs
//! Что проверяет: решение 672 — сообщение о закрытой сделке группы докупки и общий возврат USDT (core/deal_closed_group.rs):
//! - случай 25.12: первой сделки группы в общем возврате нет, затраты ложатся на вложенную — её сообщение ждёт возврата, факт в нём
//!   уже с затратами, отдельного «Итога группы» нет;
//! - остальные сделки группы — без задержки, в любом порядке закрытия;
//! - возврат сорван — сообщение уходит; перезапуск — тоже: и ждавшей возврата, и той, чьё сообщение не успело уйти.
//!
//! Площадки повторяют запись (tests/return_624_common): перевод 58.69 USDT, комиссия вывода 0.15 — ушло 58.84. Как 58.84 делится между
//! сделками и сколько вложено — параметры теста.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{return_624_common, sold_587_common, replay_587_common}.

mod receipts_common;
mod replay_587_common;
mod return_624_common;
mod sold_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;

use std::path::Path;

use arb::core::Core;
use arb::core::cash_return_parts::put;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::coin_group::{dropped, join};
use arb::core::coin_key::CoinKey;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::{DealGroup, GroupSum};
use arb::core::ledger::{finish, save};
use arb::storage::journal::Journal;
use return_624_common::{ended, notified, tape, up};
use rust_decimal::Decimal;
use sold_587_common::base::dir;
use sold_587_common::{d, deal, jct, sold, wait_deal};
use usdt277_common::v;

const LEAD: &str = "n1JCT";
const NEXT: &str = "n2JCT";
const TITLE: &str = "Сделка закрыта";

async fn start(path: &Path) -> (Core, Journal) {
    let (core, j, ..) = up(path, 60, (tape(""), tape(""))).await;
    (core, j)
}

/// Сделка группы: куплено на DEX, продано на BingX на `usdt`, в плюс 0.02 до затрат возврата.
fn selling(id: &str, usdt: &str) -> Deal {
    let mut x = jct(id);
    (x.direction.buy_on, x.direction.sell_on, x.at) = (v("bsc_dex"), v("bingx"), v("bingx"));
    x.sells[0].request.venue = v("bingx");
    (x.sells[0].filled_qty, x.sells[0].avg_price) = (d(usdt) * d("100"), d("0.01"));
    x.sells[0].fees.clear();
    (x.proceeds, x.qty, x.step) = (sold(&x), Decimal::ZERO, Step::Selling);
    (x.invested, x.spent) = (x.proceeds - d("0.02"), Decimal::ZERO);
    x.group = Some(Box::new(DealGroup::new(LEAD)));
    x
}

async fn close(core: &Core, id: &str, usdt: &str) {
    let mut x = selling(id, usdt);
    save(core, &x).await;
    finish(core, &mut x, Step::Closed, "продано").await;
}

/// Последняя вложенная не состоялась — общий возврат уходит.
fn go(core: &Core) {
    dropped(core, &CoinKey::of(&jct(LEAD).direction.asset), LEAD);
}

fn waits(core: &Core, id: &str) -> bool {
    deal(core, id).closed_notice.is_some()
}

/// Сообщение сделки ушло; возвращает её.
async fn told(core: &Core, id: &str) -> Deal {
    let x = wait_deal(core, id, |x| x.closed_notice.is_none()).await;
    assert!(x.closed_notice.is_none(), "{id}: сообщение не ушло: {:?}", x.timeline);
    x
}

#[tokio::test]
async fn the_deal_that_pays_for_the_return_is_told_after_it() {
    let (core, j) = start(&dir("n672pays")).await;
    join(&core, LEAD);
    // Первая сделка группы в общий возврат не попала.
    close(&core, NEXT, "58.84").await;
    assert!(waits(&core, NEXT), "сообщение ушло до общего возврата");
    assert_eq!(deal(&core, NEXT).result_usd, Some(d("0.02")));
    assert_eq!(notified(&j, TITLE, 0).await, 0);
    go(&core);
    wait_deal(&core, NEXT, ended).await;
    let x = told(&core, NEXT).await;
    assert!(matches!(x.usdt_return, Some(UsdtReturn::Done { .. })), "{:?}", x.usdt_return);
    assert_eq!((x.return_cost_usd, x.result_usd), (Some(d("0.15")), Some(d("-0.13"))));
    assert!(!x.group.unwrap().total_due, "второе сообщение о той же сделке");
    assert_eq!(notified(&j, TITLE, 1).await, 1);
}

#[tokio::test]
async fn other_deals_of_the_group_are_told_at_once() {
    // Кто закрылся первым; затраты в обоих случаях — на первой сделке группы.
    for (name, order) in [("n672lead", [LEAD, NEXT]), ("n672next", [NEXT, LEAD])] {
        let (core, j) = start(&dir(name)).await;
        join(&core, LEAD);
        for id in order {
            close(&core, id, if id == LEAD { "30" } else { "28.84" }).await;
            assert!(id != order[0] || waits(&core, id), "{name}: затраты пока на {id}");
        }
        told(&core, NEXT).await;
        assert!(waits(&core, LEAD), "{name}: сообщение ушло до общего возврата");
        assert_eq!(notified(&j, TITLE, 1).await, 1, "{name}");
        go(&core);
        wait_deal(&core, LEAD, ended).await;
        let x = told(&core, LEAD).await;
        assert_eq!((x.return_cost_usd, x.result_usd), (Some(d("0.15")), Some(d("-0.13"))), "{name}");
        assert_eq!(deal(&core, NEXT).result_usd, Some(d("0.02")), "{name}");
    }
}

#[tokio::test]
async fn a_failed_return_does_not_lose_the_message() {
    let path = dir("n672fail");
    let (core, j) = start(&path).await;
    join(&core, LEAD);
    close(&core, NEXT, "58.84").await;
    // База не принимает записи сделки — перевод не начинается (решение 587).
    let c = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    let sql = format!(
        "CREATE TRIGGER stop_672 BEFORE INSERT ON core_state WHEN NEW.kind = 'deal' AND NEW.id = '{NEXT}' \
         BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END"
    );
    c.execute_batch(&sql).unwrap();
    go(&core);
    let x = wait_deal(&core, NEXT, ended).await;
    assert!(matches!(x.usdt_return, Some(UsdtReturn::NotReturned { .. })), "{:?}", x.usdt_return);
    told(&core, NEXT).await;
    assert_eq!(notified(&j, TITLE, 1).await, 1);
}

#[tokio::test]
async fn a_restart_does_not_lose_the_message() {
    // Ждала общего возврата — перезапуск его потерял.
    let path = dir("n672wait");
    let (core, _) = start(&path).await;
    join(&core, LEAD);
    close(&core, NEXT, "58.84").await;
    drop(core);
    let (core, j) = start(&path).await;
    told(&core, NEXT).await;
    assert_eq!(notified(&j, TITLE, 1).await, 1);

    // Возврат уже в первой сделке, а записаться об этом и уйти сообщение вложенной не успели.
    let path = dir("n672shared");
    let (core, _) = start(&path).await;
    let (mut lead, mut next) = (selling(LEAD, "30"), selling(NEXT, "28.84"));
    let (amount, from, to) = (d("58.84"), v("bingx"), v("bsc_dex"));
    put(&mut lead, UsdtReturn::Done { amount, credited: d("58.69"), from: from.clone(), to, sent: Some(amount), fee_usd: None, cur: None, no: None, cost: None, swaps: vec![], rest: None });
    lead.group.as_mut().unwrap().sum = Some(GroupSum { deals: vec![NEXT.into()], others: d("0.02"), usdt: d("28.84"), cur: None });
    next.group.as_mut().unwrap().wait = Some((from, d("28.84")));
    next.closed_notice = Some("продано".into());
    for x in [&mut lead, &mut next] {
        (x.step, x.result_usd) = (Step::Closed, Some(d("0.02")));
        save(&core, x).await;
    }
    drop(core);
    let (core, j) = start(&path).await;
    let x = told(&core, NEXT).await;
    assert_eq!(x.group.unwrap().shared_in.as_deref(), Some(LEAD));
    assert_eq!(notified(&j, TITLE, 1).await, 1);
}
