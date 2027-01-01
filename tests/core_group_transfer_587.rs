//! Файл: tests/core_group_transfer_587.rs
//! Что делает: решение 587 — перевод USDT не начинается, пока база не приняла запись, и обе стороны падения. Площадки повторяют
//! запись (tests/replay_587_common): сеть USDT BEP20 BingX (комиссия 0.15) и перевод 58.69 USDT (0x3263…0835, проверен в
//! tests/core_sold_transfer_587.rs) — ушло 58.84. Как 58.84 делится между сделками — параметр теста.
//! - общий возврат группы: не записался носитель или вложенная — вывода нет, причина «база не приняла запись»;
//! - база ожила — «Перегнать» отправляет всю сумму один раз;
//! - перевод ушёл, а итог не записался: после второго запуска — «проверьте, ушёл ли перевод», сам бот второй раз не переводит;
//! - одиночный возврат бота и «Перегнать» — так же;
//! - решение 611: заданы повторы usdt.return_retry_* — отказ базы на первой попытке повторяется сам, вывод один.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/{sold_587_common, usdt277_common, replay_587_common}.

mod replay_587_common;
mod sold_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;

use std::path::Path;

use arb::core::Core;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::coin_group::{dropped, join};
use arb::core::coin_key::CoinKey;
use arb::core::deal::{Deal, Step};
use arb::core::deal_group::DealGroup;
use arb::core::ledger::{finish, save};
use arb::core::manual_cash::usdt_records;
use arb::core::types::ManualAction;
use replay_587_common::{Moved, Replay, Tape};
use rust_decimal::Decimal;
use sold_587_common::base::{dir, start as start_plain, start_with};
use sold_587_common::{d, deal, jct, press, sold, wait_deal};
use usdt277_common::v;

const HASH: &str = "0x3263576c6e5102aa5d25fcfbf93717423687652f2a6dbd04d205523318f20835";
const LEAD: &str = "t1JCT";
const OTHER: &str = "t2JCT";

async fn stand(path: &Path) -> (Core, Replay) {
    stand_retry(path, None).await
}

/// retry — (usdt.return_retry_s, usdt.return_retries_max).
async fn stand_retry(path: &Path, retry: Option<(u64, u64)>) -> (Core, Replay) {
    let tape = || Tape {
        coin: Some(Decimal::ZERO).into(),
        moved: Some(Moved { hash: HASH.into(), credited: d("58.69") }),
        cash: d("100").into(),
        ..Default::default()
    };
    let start = async |set| start_with(path, retry, set).await.0;
    let (core, cex, _) = stand::stand(start, vec![], (tape(), tape())).await;
    (core, cex)
}

/// База не принимает записи сделки `id`, для которых верно `when`; None — снова принимает.
fn block(path: &Path, id: &str, when: Option<&str>) {
    let c = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    let sql = when.map_or("DROP TRIGGER stop_587".to_string(), |w| {
        format!(
            "CREATE TRIGGER stop_587 BEFORE INSERT ON core_state WHEN NEW.kind = 'deal' AND NEW.id = '{id}' AND {w} \
             BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END"
        )
    });
    c.execute_batch(&sql).unwrap();
}

/// Куплено на DEX, бот продал всё на BingX на `usdt` (комиссия не взята — параметр теста).
fn selling(id: &str, usdt: &str) -> Deal {
    let mut x = jct(id);
    (x.direction.buy_on, x.direction.sell_on, x.at) = (v("bsc_dex"), v("bingx"), v("bingx"));
    x.sells[0].request.venue = v("bingx");
    (x.sells[0].filled_qty, x.sells[0].avg_price) = (d(usdt) * d("100"), d("0.01"));
    x.sells[0].fees.clear();
    (x.proceeds, x.qty, x.step) = (sold(&x), Decimal::ZERO, Step::Selling);
    x
}

/// Группа из двух сделок закрыта обычным путём, общий возврат 58.84 запущен.
async fn close_group(core: &Core) {
    join(core, LEAD);
    for (id, usdt) in [(LEAD, "30"), (OTHER, "28.84")] {
        let mut x = selling(id, usdt);
        x.group = Some(Box::new(DealGroup::new(LEAD)));
        save(core, &x).await;
        finish(core, &mut x, Step::Closed, "продано").await;
        assert!(deal(core, id).group.unwrap().wait.is_some(), "{id}: ждёт общего возврата");
    }
}

fn go(core: &Core) {
    dropped(core, &CoinKey::of(&jct(LEAD).direction.asset), LEAD);
}

/// Причина «не вернулись» и сумма.
async fn lost(core: &Core, id: &str) -> (String, Decimal) {
    let ended = |x: &Deal| matches!(x.usdt_return, Some(UsdtReturn::NotReturned { .. } | UsdtReturn::Done { .. }));
    match wait_deal(core, id, ended).await.usdt_return {
        Some(UsdtReturn::NotReturned { why, amount, .. }) => (why, amount),
        other => panic!("{id}: ждали «не вернулись», а {other:?}"),
    }
}

/// Сколько выводов площадка получила и на какие суммы.
fn sent(cex: &Replay) -> Vec<Decimal> {
    cex.tape.withdrawn.lock().unwrap().iter().map(|w| w.amount).collect()
}

/// «Перегнать»; возвращает, когда вернулись.
async fn again(core: &Core, id: &str) {
    press(core, ManualAction::UsdtRetry { deal_id: id.into(), not_sent: None, small: false }).await.unwrap();
    let x = wait_deal(core, id, |x| matches!(x.usdt_return, Some(UsdtReturn::Done { .. }))).await;
    assert!(matches!(x.usdt_return, Some(UsdtReturn::Done { .. })), "{:?}", x.usdt_return);
}

#[tokio::test]
async fn group_transfer_waits_for_every_record() {
    for broken in [LEAD, OTHER] {
        let path = dir(&format!("t587{broken}"));
        let (core, cex) = stand(&path).await;
        close_group(&core).await;
        block(&path, broken, Some("1"));
        go(&core);
        let (why, amount) = lost(&core, LEAD).await;
        assert!(why.contains("база не приняла запись"), "{why}");
        assert_eq!((amount, sent(&cex)), (d("58.84"), vec![]), "{broken}: вывода нет");
        block(&path, broken, None);
        again(&core, LEAD).await;
        assert_eq!(sent(&cex), vec![d("58.84")], "{broken}: один вывод на всю группу");
    }
}

#[tokio::test]
async fn sent_but_not_recorded_asks_to_check_after_restart() {
    let path = dir("t587sent");
    let (core, cex) = stand(&path).await;
    close_group(&core).await;
    // Записи до перевода проходят, итог «вернулись» — нет.
    block(&path, LEAD, Some("json_extract(NEW.body, '$.usdt_return.state') = 'done'"));
    go(&core);
    wait_deal(&core, LEAD, |x| matches!(x.usdt_return, Some(UsdtReturn::Done { .. }))).await;
    assert_eq!(sent(&cex), vec![d("58.84")]);
    tokio::time::sleep(std::time::Duration::from_millis(300)).await;
    block(&path, LEAD, None);
    let (next, _) = start_plain(&path, None).await;
    let (why, amount) = lost(&next, LEAD).await;
    assert!(why.contains("ушёл ли перевод"), "{why}");
    assert_eq!(amount, d("58.84"));
    let r = usdt_records(&next, &deal(&next, LEAD));
    assert_eq!(r[0].button("usdt_retry").unwrap().title, "Не ушёл — перегнать");
    assert!(r[0].text.contains("проверьте на обеих площадках"), "{}", r[0].text);
    // Деньги вложенной числит носитель — своей кнопки «Перегнать» у неё нет.
    let y = deal(&next, OTHER);
    assert_eq!((y.usdt_return.is_none(), y.group.unwrap().shared_in.as_deref()), (true, Some(LEAD)));
}

#[tokio::test]
async fn single_return_and_press_wait_for_record() {
    let path = dir("t587one");
    let (core, cex) = stand(&path).await;
    let mut x = selling("s1JCT", "58.84");
    save(&core, &x).await;
    block(&path, "s1JCT", Some("1"));
    finish(&core, &mut x, Step::Closed, "продано").await;
    assert!(lost(&core, "s1JCT").await.0.contains("база не приняла запись"));
    press(&core, ManualAction::UsdtRetry { deal_id: "s1JCT".into(), not_sent: None, small: false }).await.unwrap();
    let y = wait_deal(&core, "s1JCT", |x| matches!(&x.usdt_return, Some(UsdtReturn::NotReturned { why, .. }) if why.starts_with("«Перегнать»"))).await;
    assert!(matches!(&y.usdt_return, Some(UsdtReturn::NotReturned { why, .. }) if why.contains("база не приняла запись")));
    assert!(sent(&cex).is_empty(), "без записи вывода нет");
    block(&path, "s1JCT", None);
    again(&core, "s1JCT").await;
    assert_eq!(sent(&cex), vec![d("58.84")]);
}

#[tokio::test]
async fn first_refusal_of_base_is_retried_by_settings() {
    let path = dir("t611retry");
    let (core, cex) = stand_retry(&path, Some((1, 5))).await;
    let mut x = selling("r1JCT", "58.84");
    save(&core, &x).await;
    block(&path, "r1JCT", Some("1"));
    finish(&core, &mut x, Step::Closed, "продано").await;
    let waits = |x: &Deal| matches!(&x.usdt_return, Some(UsdtReturn::Retrying { why, .. }) if why.contains("база не приняла запись"));
    assert!(waits(&wait_deal(&core, "r1JCT", waits).await), "ждёт повтора, а не человека");
    assert!(sent(&cex).is_empty(), "без записи вывода нет");
    block(&path, "r1JCT", None);
    let y = wait_deal(&core, "r1JCT", |x| matches!(x.usdt_return, Some(UsdtReturn::Done { .. }))).await;
    assert!(matches!(y.usdt_return, Some(UsdtReturn::Done { .. })), "{:?}", y.usdt_return);
    assert_eq!(sent(&cex), vec![d("58.84")], "один вывод");
}
