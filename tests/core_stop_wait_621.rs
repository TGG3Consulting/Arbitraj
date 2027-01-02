//! Файл: tests/core_stop_wait_621.rs
//! Что проверяет: решение 621 — выход из шага «Перевод» кнопкой «Прекратить ожидание» и позднее зачисление
//! (данные — tests/stop_621_common). Шаг сделки после выхода ставится так же, как в executor.rs.
//! - кнопка появляется у перевода дольше нормы; одного подтверждения мало; база не приняла запись — ждём дальше;
//! - после выхода сделка остановлена, продать монеты в пути нельзя, ни одного ордера и нового вывода;
//! - монеты пришли — внесены один раз, сделка остановлена на получателе;
//! - продано вручную раньше прихода — вопрос и запись о получателе, учёт прихода не считает, деньги сами не едут;
//! - вывод отклонён, продано на отправителе — вопрос и запись о нём.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/stop_621_common.

mod replay_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod stop_621_common;
mod usdt277_common;
mod usdt_return_common;

use std::time::Duration;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::Step;
use arb::core::manual_own::stop_book::place;
use arb::core::types::{ManualAction, RecordKind};
use arb::notify::human::venue;
use replay_587_common::shop::Status;
use rust_decimal::Decimal;
use stop_621_common::{Case, d, stuck, tape};
use usdt_return_common::dir;
use usdt277_common::v;

#[tokio::test]
async fn late_coins_are_booked_once_and_nothing_is_sent() {
    let mut c = stuck(&dir("621late"), "s1CAKE", tape(true)).await;
    c.stop().await;
    c.halt().await;
    assert!(c.closed("sell_now").unwrap().contains("в пути"));
    for a in [ManualAction::SellHalted { deal_id: c.id.into(), net: None }, ManualAction::SellHaltedReturn { deal_id: c.id.into(), net: None }] {
        assert!(c.press(a).await.unwrap_err().contains("в пути"));
    }
    c.arrive("сделка остановлена — продайте кнопкой").await;
    let x = c.deal();
    assert_eq!((x.step, x.at.clone(), x.transit_to.clone(), x.qty), (Step::Halted, v("bsc_dex"), None, d("9.8")));
    assert_eq!((x.transfers.len(), place(c.id), c.asked()), (2, None, (0, 1)));
}

#[tokio::test]
async fn sold_by_hand_first_then_arrival_changes_nothing() {
    let mut c = stuck(&dir("621sold"), "s2CAKE", tape(true)).await;
    c.stop().await;
    c.halt().await;
    // Вопрос называет ту площадку, куда запишутся деньги, — получателя.
    let (ask, confirm) = question(&c);
    let to = venue("bsc_dex");
    assert!(ask.contains(&format!("вы получили на {to}")) && !ask.contains(&venue("bingx")), "{ask}");
    assert!(ask.contains(&format!("Продали на другой площадке — сначала переведите деньги на {to}")), "{ask}");
    assert!(ask.contains("бот ваш ввод не повезёт") && !ask.contains("бот сам вернёт") && confirm.contains("«Перегнать»"), "{ask} {confirm}");
    c.press(ManualAction::SoldManually { deal_id: c.id.into(), usdt: "50".into(), at: Some(v("bsc_dex")), cur: None }).await.unwrap();
    let before = c.deal();
    assert_eq!(before.human_sales[0].venue, v("bsc_dex"));
    assert_eq!((before.step, before.proceeds, before.qty), (Step::Closed, d("50"), Decimal::ZERO));
    assert!(matches!(&before.usdt_return, Some(UsdtReturn::NotReturned { at, .. }) if *at == v("bsc_dex")), "{:?}", before.usdt_return);
    c.arrive("сделка уже закрыта").await;
    let after = c.deal();
    assert_eq!((after.proceeds, after.qty, after.result_usd, after.step), (before.proceeds, before.qty, before.result_usd, before.step));
    assert_eq!(c.asked(), (0, 1), "деньги сами не едут");
}

/// Вопрос кнопки «Продано вручную» и подтверждение.
fn question(c: &Case) -> (String, String) {
    let r = c.core.manual_records().into_iter().find(|r| r.kind == RecordKind::Halted && r.deal_id == c.id).unwrap();
    let b = r.button("sold_man").unwrap();
    (b.input.clone().unwrap(), b.confirm.clone())
}

#[tokio::test]
async fn sold_on_the_sender_after_the_refusal_stays_there() {
    let mut c = stuck(&dir("621sender"), "s4CAKE", tape(true)).await;
    c.stop().await;
    c.halt().await;
    *c.cex.tape.status.lock().unwrap() = Status::Rejected;
    c.search("перевода не было").await;
    let (ask, _) = question(&c);
    assert!(ask.contains(&format!("вы получили на {}", venue("bingx"))) && !ask.contains(&venue("bsc_dex")), "{ask}");
    c.press(ManualAction::SoldManually { deal_id: c.id.into(), usdt: "50".into(), at: Some(v("bingx")), cur: None }).await.unwrap();
    let x = c.deal();
    assert_eq!((x.step, x.proceeds, x.human_sales[0].venue.clone()), (Step::Closed, d("50"), v("bingx")));
    assert!(x.usdt_return.is_none(), "деньги уже на площадке покупки: {:?}", x.usdt_return);
    assert_eq!(c.asked(), (0, 1));
}

#[tokio::test]
async fn refused_record_keeps_waiting() {
    let path = dir("621base");
    let c = stuck(&path, "s3CAKE", tape(true)).await;
    let db = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    db.execute_batch("CREATE TRIGGER stop_621 BEFORE INSERT ON core_state WHEN NEW.kind = 'transfer_late' BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END").unwrap();
    let e = c.press(ManualAction::StopTransferWait { deal_id: c.id.into(), sure: true }).await.unwrap_err();
    assert!(e.contains("ожидание продолжается"), "{e}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!c.task.is_finished() && c.row().is_some() && place(c.id).is_none());
    c.task.abort();
}
