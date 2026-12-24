//! Файл: tests/core_stop_wait_621.rs
//! Что проверяет: решение 621 — выход из шага «Перевод» кнопкой «Прекратить ожидание» и позднее зачисление
//! (данные — tests/stop_621_common). Шаг сделки после выхода ставится так же, как в executor.rs.
//! - кнопка появляется у перевода дольше нормы; одного подтверждения мало; база не приняла запись — ждём дальше;
//! - после выхода сделка остановлена, продать монеты в пути нельзя, ни одного ордера и нового вывода;
//! - монеты пришли — внесены один раз, сделка остановлена на получателе;
//! - продано вручную раньше прихода — учёт прихода не считает, деньги сами не едут.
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
use arb::core::types::ManualAction;
use rust_decimal::Decimal;
use stop_621_common::{d, stuck, tape};
use usdt_return_common::dir;
use usdt277_common::v;

#[tokio::test]
async fn late_coins_are_booked_once_and_nothing_is_sent() {
    let mut c = stuck(&dir("621late"), "s1CAKE", tape(true)).await;
    c.stop().await;
    c.halt().await;
    assert!(c.closed("sell_now").unwrap().contains("в пути"));
    for a in [ManualAction::SellHalted { deal_id: c.id.into() }, ManualAction::SellHaltedReturn { deal_id: c.id.into() }] {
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
    c.press(ManualAction::SoldManually { deal_id: c.id.into(), usdt: "50".into() }).await.unwrap();
    let before = c.deal();
    assert_eq!((before.step, before.proceeds, before.qty), (Step::Closed, d("50"), Decimal::ZERO));
    assert!(matches!(&before.usdt_return, Some(UsdtReturn::NotReturned { at, .. }) if *at == v("bsc_dex")), "{:?}", before.usdt_return);
    c.arrive("сделка уже закрыта").await;
    let after = c.deal();
    assert_eq!((after.proceeds, after.qty, after.result_usd, after.step), (before.proceeds, before.qty, before.result_usd, before.step));
    assert_eq!(c.asked(), (0, 1), "деньги сами не едут");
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
