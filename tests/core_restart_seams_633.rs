//! Файл: tests/core_restart_seams_633.rs
//! Что проверяет: решение 633 — приход USDT, найденный после перезапуска, перекладывается на торговый счёт биржи, только если на
//! счёте зачисления лежат свои деньги (fund_book_restart/covers.rs), и в режиме «Стоп» тоже:
//! - возврат закрытой сделки «<сделка>u» и перевод вне сделки «tu…»;
//! - на счёте чужие 100 USDT и приход — переложен ровно приход; только чужие — ничего, тревога «переведите вручную»;
//! - баланс показал приход со второго раза — переложен; закрытие сделки второй проверки не ждёт;
//! - счёт пуст, на торговом сумма есть: ничья — ничего, без тревоги; другой сделки — тревога;
//! - резерв другой сделки — на торговом или по книге на счёте зачисления — своему приходу не мешает.
//!
//! Данные — tests/return_624_common: записанный перевод 58.69 USDT (0x3263…0835), ушло 58.84; направление DEX → BingX, остатки счетов —
//! параметры теста. Книга денег одна на процесс — случаи идут по очереди.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{return_624_common, replay_587_common}.

mod receipts_common;
mod replay_587_common;
mod return_624_common;
mod sold_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;

use std::path::{Path, PathBuf};
use std::time::Duration;

use arb::core::Core;
use arb::core::cash_accepted::mark;
use arb::core::cash_return_parts::put;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::cash_transfer::clue::{self, Clue};
use arb::core::cash_transfer::find::round;
use arb::core::cash_transfer::record::{KIND, Open};
use arb::core::cash_transfer::{Stage, stage};
use arb::core::deal::Deal;
use arb::core::fund_book_rows::records;
use arb::core::ledger::save;
use arb::core::persist;
use arb::core::risk::Mode;
use arb::core::types::Transfer;
use arb::gateway::fund_book::{self, Key, Step};
use replay_587_common::inner::Inner;
use replay_587_common::{Replay, Tape};
use return_624_common::past::accepted_by_venue;
use return_624_common::{HASH, credited, ended, going, going_sum, moved};
use rust_decimal::Decimal;
use serde_json::json;
use sold_587_common::base::{dir, start_with};
use sold_587_common::{d, wait_deal};
use usdt277_common::{usdt, v};

fn key(relay: &str) -> Key {
    Key { relay: relay.into(), venue: "bingx".into(), ticker: "USDT".into() }
}

/// Деньги другой сделки на счёте зачисления. Время — настоящее: at = 0 значит «старый учёт», такая запись после запуска не считается
/// чужими деньгами, пока не сверена с балансом (решение 523, gateway/fund_book_legacy.rs).
fn on_fund(sum: &str) -> Step {
    Step::OnWithdrawAcc { amount: d(sum), op_id: "1".into(), at: chrono::Utc::now().timestamp_millis() }
}

/// Вывод с DEX, принятый до перезапуска.
fn sent() -> Transfer {
    Transfer { venue: v("bsc_dex"), venue_ref: HASH.into(), fee: None, ..accepted_by_venue() }
}

/// База прошлого запуска: возврат сделки DEX → BingX принят, хеш известен, итог не записан.
/// `reserve` — невернувшаяся выручка другой сделки на BingX.
async fn deal_before(id: &str, reserve: Option<&str>) -> PathBuf {
    let path = dir(&format!("s633{id}"));
    let (core, _) = start_with(&path, None, vec![]).await;
    let mut x = going(id);
    (x.direction.buy_on, x.direction.sell_on, x.at, x.usdt_return) = (v("bingx"), v("bsc_dex"), v("bsc_dex"), None);
    x.sells[0].request.venue = v("bsc_dex");
    put(&mut x, UsdtReturn::Pending { amount: d("58.84"), from: v("bsc_dex"), to: v("bingx"), cur: None, no: None, unasked: false });
    save(&core, &x).await;
    if let Some(sum) = reserve {
        save(&core, &going_sum(&format!("{id}held"), d(sum))).await;
    }
    let relay = format!("{id}u");
    mark(&core, &relay, &v("bsc_dex"), d("58.84"), clue::of(&sent(), (&usdt(), &usdt()))).await;
    // След — в той же записи, что и «принят»: процесс, упавший сразу после неё, вывод найдёт.
    let all: Vec<Deal> = persist::load(&core.inner.deps.db, "deal").await.unwrap();
    let was = &all.iter().find(|x| x.id == id).unwrap().usdt_accepted[0].clue;
    assert!(was.known() && was.sent.as_ref().is_some_and(|t| t.venue_ref == HASH) && was.tx.is_none(), "{was:?}");
    clue::sent(&core, &relay, &sent(), (&usdt(), &usdt()));
    stage(&core, &relay, Stage::OnChain { tx: HASH.into() });
    for _ in 0..200 {
        let all: Vec<Deal> = persist::load(&core.inner.deps.db, "deal").await.unwrap();
        if all.iter().any(|x| x.id == id && x.usdt_accepted.first().is_some_and(|a| a.clue.tx.is_some())) {
            return path;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    panic!("{id}: след вывода не записан");
}

/// База прошлого запуска: перевод USDT вне сделки с известным хешем.
async fn move_before(id: &str) -> PathBuf {
    let path = dir(&format!("s633{id}"));
    let (core, _) = start_with(&path, None, vec![]).await;
    let mut x = Open::new(id, ("bsc_dex/w7".into(), "bingx".into()), d("58.84"), "USDT".into());
    x.clue = Clue { coins: Some(Box::new((usdt(), usdt()))), sent: Some(Box::new(sent())), ask: None, tx: Some(HASH.into()) };
    persist::save(&core.inner.deps.db, KIND, id, &x).await.unwrap();
    path
}

/// Новый запуск («Стоп», как всегда после старта): BingX с остатками счёта зачисления и торгового.
async fn alive(path: &Path, x: Inner) -> (Core, Replay) {
    let extra = vec![
        (None, "risk.outcome_poll_s", json!(1)),
        (None, "ledger.reconcile_interval_s", json!(1)),
        (None, "ledger.reconcile_confirm_rounds", json!(100)),
        (Some("bingx"), "transfer.max_time_s", json!(60)),
        (Some("bingx"), "venue.deposit_to_spot", json!(true)),
    ];
    let cex = Tape { coin: Some(Decimal::ZERO).into(), moved: moved(""), inner: Some(x), ..Default::default() };
    let dex = Tape { coin: Some(Decimal::ZERO).into(), ..Default::default() };
    let (core, cex, _) = stand::stand(async |set| start_with(path, None, set).await.0, extra, (cex, dex)).await;
    assert_eq!(core.control().mode, Mode::Stopped);
    (core, cex)
}

/// Переложено и остаток счёта зачисления.
fn moves(cex: &Replay) -> (Vec<Decimal>, Decimal) {
    let x = cex.tape.inner.as_ref().unwrap();
    (x.shifted.lock().unwrap().clone(), *x.fund.lock().unwrap())
}

fn unknown(relay: &str) -> bool {
    matches!(fund_book::step(&key(&format!("{relay}:in"))), Ok(Some(Step::Unknown { .. })))
}

/// Вторая проверка счетов — через ledger.reconcile_interval_s (1 с).
async fn second_look() {
    tokio::time::sleep(Duration::from_millis(2500)).await;
}

/// Возврат сделки после перезапуска: приход найден.
async fn returned(id: &str, reserve: Option<&str>, x: Inner) -> Replay {
    let path = deal_before(id, reserve).await;
    let (core, cex) = alive(&path, x).await;
    let x = wait_deal(&core, id, ended).await;
    assert_eq!(credited(&x), d("58.69"));
    second_look().await;
    cex
}

/// Перевод вне сделки после перезапуска: приход найден, запись снята.
async fn relayed(id: &str, x: Inner) -> Replay {
    let path = move_before(id).await;
    let (core, cex) = alive(&path, x).await;
    for _ in 0..200 {
        if core.inner.usdt_moves.open.lock().unwrap().is_empty() {
            second_look().await;
            return cex;
        }
        round(&core);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{id}: приход не найден");
}

fn accounts(fund: &str, spot: &str) -> Inner {
    Inner::new(d(fund), d(spot))
}

#[tokio::test]
async fn only_own_money_is_moved_after_a_restart() {
    // Чужие 100 USDT на счёте зачисления — деньги другой сделки по книге.
    let other = key("s633otherJCT");
    fund_book::set(&other, |_| Some(on_fund("100"))).unwrap();
    let own = || (vec![d("58.69")], d("100"));

    let cex = returned("a1JCT", None, accounts("158.69", "0")).await;
    assert_eq!(moves(&cex), own(), "переложен ровно приход");
    assert_eq!(moves(&relayed("tu633a", accounts("158.69", "0")).await), own());
    // Выручка другой сделки (500) ждёт на торговом — на счёте зачисления её нет.
    assert_eq!(moves(&returned("a2JCT", Some("500"), accounts("158.69", "500")).await), own());
    // Она же по книге на счёте зачисления и в резерве — вычитается один раз.
    let held = key("a7JCTheld");
    fund_book::set(&held, |_| Some(on_fund("500"))).unwrap();
    assert_eq!(moves(&returned("a7JCT", Some("500"), accounts("658.69", "0")).await), (vec![d("58.69")], d("600")));
    fund_book::set(&held, |_| Some(Step::Done)).unwrap();
    // Прихода на счёте нет (переложен до перезапуска, запись книги не дошла до базы), лежат только чужие.
    let cex = returned("a3JCT", None, accounts("100", "0")).await;
    assert_eq!((moves(&cex), unknown("a3JCTu")), ((vec![], d("100")), true), "чужое не тронуто");
    let row = records().into_iter().find(|r| r.object_id.starts_with("a3JCTu:in@")).unwrap();
    assert!(row.reason.contains("не было") && row.reason.contains("переведите USDT на торговый вручную"), "{}", row.reason);
    let cex = relayed("tu633b", accounts("100", "0")).await;
    assert_eq!((moves(&cex), unknown("tu633b")), ((vec![], d("100")), true));
    // Баланс отстал: приход виден со второго раза, на торговом всё это время лежат прочие 500.
    let late = Inner { late: d("58.69").into(), ..accounts("100", "500") };
    let cex = returned("a4JCT", None, late).await;
    assert_eq!((moves(&cex), unknown("a4JCTu")), (own(), false));
    fund_book::set(&other, |_| Some(Step::Done)).unwrap();

    // Счёт зачисления пуст, сумма на торговом ничья — уже там; деньги другой сделки — не доказательство.
    let cex = returned("a5JCT", None, accounts("0", "58.69")).await;
    assert_eq!((moves(&cex), unknown("a5JCTu")), ((vec![], Decimal::ZERO), false));
    let theirs = Step::OnTradingAcc { amount: d("58.69"), op_id: "2".into(), at: 0 };
    fund_book::set(&other, |_| Some(theirs)).unwrap();
    let cex = returned("a6JCT", None, accounts("0", "58.69")).await;
    assert_eq!((moves(&cex), unknown("a6JCTu")), ((vec![], Decimal::ZERO), true));
    fund_book::set(&other, |_| Some(Step::Done)).unwrap();
}
