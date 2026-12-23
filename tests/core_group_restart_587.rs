//! Файл: tests/core_group_restart_587.rs
//! Что делает: решение 587 — общий возврат группы докупки и падение процесса между записями в базу. Носитель и вложенная
//! сделка закрыты, общий возврат уходит по-настоящему (coin_group_flush.rs), одну из записей база не принимает (триггер на
//! настоящей SQLite), затем второй запуск ядра на той же базе:
//! - не записался носитель — обе «не вернулись» каждая на свою сумму, кнопка «Перегнать» есть, сам бот не переводит;
//! - не записалась вложенная — её выручка в возврате носителя, как раньше;
//! - записались обе, носитель закончил возврат — ничего не меняется.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/sold_587_common (живая PIT).

mod sold_587_common;

use std::path::Path;

use arb::core::Core;
use arb::core::cash_return_state::{UsdtReturn, set};
use arb::core::coin_group::{after_close, dropped, hold_parts, join};
use arb::core::coin_key::CoinKey;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::ledger::save;
use arb::core::manual_cash::retry_block;
use rust_decimal::Decimal;
use sold_587_common::base::{dir, entries, start};
use sold_587_common::{deal, pit, sold, v, wait_deal};

const LEAD: &str = "g1PIT";
const OTHER: &str = "g2PIT";

/// Запрос к настоящему файлу учёта.
fn sql(path: &Path, text: &str) {
    let c = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute_batch(text).unwrap();
}

/// Выручка одной сделки группы — столько она ждала в общем возврате.
fn own() -> Decimal {
    sold(&pit("x"))
}

/// Сумма «не вернулись» сделки.
fn lost(x: &Deal) -> Option<Decimal> {
    match &x.usdt_return {
        Some(UsdtReturn::NotReturned { amount, .. }) => Some(*amount),
        _ => None,
    }
}

/// Группа закрыта, общий возврат ушёл и не дошёл; запись сделки `broken` база не принимала. Ядро первого запуска.
async fn returned(path: &Path, broken: Option<&str>) -> Core {
    let (core, _) = start(path, None).await;
    // Пока ещё одна сделка группы «до покупки», общий возврат ждёт; её отказ его и запускает.
    join(&core, LEAD);
    for id in [LEAD, OTHER] {
        let mut x = pit(id);
        (x.step, x.qty) = (Step::Closed, Decimal::ZERO);
        x.group = Some(Box::new(DealGroup::new(LEAD)));
        let from = x.at.clone();
        assert!(hold_parts(&mut x, vec![(from, own())]).is_empty());
        save(&core, &x).await;
        after_close(&core, &mut x).await;
    }
    if let Some(id) = broken {
        sql(
            path,
            &format!(
                "CREATE TRIGGER stop_587 BEFORE INSERT ON core_state WHEN NEW.kind = 'deal' AND NEW.id = '{id}' \
                 BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END"
            ),
        );
    }
    dropped(&core, &CoinKey::of(&pit(LEAD).direction.asset), LEAD);
    let x = wait_deal(&core, LEAD, |x| lost(x).is_some()).await;
    assert_eq!(lost(&x), Some(own() + own()), "одна часть на всю группу");
    let y = wait_deal(&core, OTHER, |y| y.group.as_ref().unwrap().shared_in.is_some()).await;
    assert!(y.usdt_return.is_none());
    // Записи первого запуска кончились — «падение»; база снова пишет.
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    if broken.is_some() {
        sql(path, "DROP TRIGGER stop_587");
    }
    core
}

#[tokio::test]
async fn bearer_not_written_each_deal_shows_its_own_money() {
    let path = dir("g587lead");
    let _first = returned(&path, Some(LEAD)).await;
    let (core, j) = start(&path, None).await;
    let (x, y) = (deal(&core, LEAD), deal(&core, OTHER));
    assert_eq!((lost(&x), lost(&y)), (Some(own()), Some(own())));
    let g = y.group.as_ref().unwrap();
    assert!(g.shared_in.is_none() && g.wait.is_none());
    assert_eq!(retry_block(&y, &v("bsc_dex"), &v("mexc")), None, "«Перегнать» доступна");
    assert!(y.timeline.iter().any(|(_, t)| t.contains("не записался") && t.contains(LEAD)));
    assert_eq!(entries(&j, "core.usdt_not_returned", OTHER).await.len(), 1);
    // Ещё один запуск: запись та же, второй строки и второго извещения нет; сам бот ничего не переводит.
    drop(core);
    let (core, j) = start(&path, None).await;
    let z = deal(&core, OTHER);
    assert_eq!((lost(&z), z.timeline.len()), (Some(own()), y.timeline.len()));
    assert_eq!(entries(&j, "core.usdt_not_returned", OTHER).await.len(), 1);
}

#[tokio::test]
async fn other_not_written_stays_in_bearers_return() {
    let path = dir("g587other");
    let _first = returned(&path, Some(OTHER)).await;
    let (core, _) = start(&path, None).await;
    let (x, y) = (deal(&core, LEAD), deal(&core, OTHER));
    assert_eq!((lost(&x), lost(&y)), (Some(own() + own()), None));
    let g = y.group.as_ref().unwrap();
    assert_eq!((g.shared_in.as_deref(), g.wait.is_none()), (Some(LEAD), true));
}

#[tokio::test]
async fn both_written_nothing_changes() {
    let path = dir("g587both");
    let first = returned(&path, None).await;
    // Носитель уже закончил общий возврат: сумма группы сделку включает — её деньги ушли с ним.
    let (at, to) = (v("bsc_dex"), v("mexc"));
    let done = UsdtReturn::Manual { amount: own() + own(), at, to, by: "тест".into(), credited: None };
    set(&first, LEAD, done, "").await;
    let was = deal(&first, OTHER);
    let (core, j) = start(&path, None).await;
    let y = deal(&core, OTHER);
    assert_eq!((lost(&y), y.timeline.len()), (None, was.timeline.len()));
    assert_eq!(y.group, was.group);
    assert!(matches!(deal(&core, LEAD).usdt_return, Some(UsdtReturn::Manual { .. })));
    assert!(entries(&j, "core.usdt_not_returned", OTHER).await.is_empty());
}
