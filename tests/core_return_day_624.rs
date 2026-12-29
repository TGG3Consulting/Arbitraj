//! Файл: tests/core_return_day_624.rs
//! Что делает: решение 624 — учёт и извещения о возвратах, выясненных позже:
//! - комиссия вчерашнего вывода пишется во вчерашний день; сделка, закрытая, пока эта запись ждала базу, из сегодняшнего итога не
//!   пропадает (core/deal_return_cost/past.rs);
//! - отложенное deal.closed, не ушедшее из-за обрыва, уходит после запуска — один раз.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/return_624_common (данные — там).

mod receipts_common;
mod replay_587_common;
mod return_624_common;
mod sold_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;

use std::sync::mpsc::channel;
use std::time::Duration;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::cash_return_parts::put;
use arb::core::ledger::save;
use arb::core::{daily, deal_return_cost};
use return_624_common::{going, notified, tape, up, yesterday};
use rust_decimal::Decimal;
use sold_587_common::base::{dir, start};
use sold_587_common::{d, deal, wait_deal};
use usdt277_common::v;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn deal_closed_while_past_day_is_written_stays_in_today() {
    let path = dir("r624day");
    let (core, _) = start(&path, None).await;
    let (old, mut new) = (going("d1JCT"), going("d2JCT"));
    for x in [&old, &new] {
        save(&core, x).await;
    }
    // Писатель базы занят: запись вчерашнего дня ждёт.
    let (go, wait) = channel::<()>();
    core.inner.deps.db.ledger().write_nowait("тест 624", move |_| {
        let _ = wait.recv();
        Ok(())
    });
    let c = core.clone();
    let cost = tokio::spawn(async move {
        deal_return_cost::past::after(&c, &old, (Decimal::ONE, Decimal::ZERO), yesterday()).await
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    let c = core.clone();
    let closed = tokio::spawn(async move {
        daily::settle(&c, &mut new, d("-7")).await;
    });
    tokio::time::sleep(Duration::from_millis(300)).await;
    drop(go);
    cost.await.unwrap();
    closed.await.unwrap();
    assert_eq!(core.inner.risk.lock().unwrap().day.final_usd, d("-7"), "сегодня — только закрытая сделка");
    let c = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    let final_of = |day: chrono::NaiveDate| {
        let sql = "SELECT body FROM daily_result WHERE day = ?1";
        let body: String = c.query_row(sql, [day.to_string()], |r| r.get(0)).unwrap();
        let v: serde_json::Value = serde_json::from_str(&body).unwrap();
        serde_json::from_value::<Decimal>(v["final_usd"].clone()).unwrap()
    };
    assert_eq!(final_of(yesterday().date_naive()), d("-1"));
    assert_eq!(final_of(chrono::Utc::now().date_naive()), d("-7"));
}

#[tokio::test]
async fn unsent_closing_notice_goes_after_start_once() {
    let path = dir("r624notice");
    let (core, _) = start(&path, None).await;
    // Возврат закончен и записан, сообщение о закрытии уйти не успело.
    for id in ["c1JCT", "c2JCT"] {
        let mut x = going(id);
        let (amount, from, to) = (d("58.84"), v("bingx"), v("bsc_dex"));
        put(&mut x, UsdtReturn::Done { amount, credited: d("58.69"), from, to, sent: Some(amount), fee_usd: None, cur: None, no: None, cost: None, swaps: vec![], rest: None });
        save(&core, &x).await;
    }
    drop(core);
    let (core, j, ..) = up(&path, 60, (tape(""), tape(""))).await;
    assert_eq!(notified(&j, "Сделка закрыта", 1).await, 1, "одна сводка");
    for id in ["c1JCT", "c2JCT"] {
        assert_eq!(wait_deal(&core, id, |x| x.closed_notice.is_none()).await.closed_notice, None);
    }
    tokio::time::sleep(Duration::from_millis(500)).await;
    drop(core);
    let (core, j, ..) = up(&path, 60, (tape(""), tape(""))).await;
    assert_eq!(notified(&j, "Сделка закрыта", 1).await, 1, "второй раз не уходит");
    assert_eq!(deal(&core, "c1JCT").closed_notice, None);
}
