//! Файл: tests/core_restart_seams_633.rs
//! Что проверяет: решение 633 — приход USDT, найденный после перезапуска, перекладывается на торговый счёт биржи, только если на
//! счёте зачисления лежат свои деньги (fund_book_restart.rs credit_covers), и в режиме «Стоп» тоже:
//! - возврат закрытой сделки «<сделка>u» и перевод вне сделки «tu…»;
//! - на счёте чужие 100 USDT и приход — переложен ровно приход; только чужие — ничего, запись «итог неизвестен»;
//! - счёт пуст, деньги уже на торговом — ничего, без тревоги.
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
use arb::core::ledger::save;
use arb::core::persist;
use arb::core::risk::Mode;
use arb::core::types::{Transfer, TransferStatus};
use arb::gateway::fund_book::{self, Key, Step};
use replay_587_common::inner::Inner;
use replay_587_common::{Replay, Tape};
use return_624_common::{HASH, credited, ended, going, moved};
use rust_decimal::Decimal;
use serde_json::json;
use sold_587_common::base::{dir, start_with};
use sold_587_common::{d, wait_deal};
use usdt277_common::{usdt, v};

fn key(relay: &str) -> Key {
    Key { relay: relay.into(), venue: "bingx".into(), ticker: "USDT".into() }
}

/// Вывод с DEX, принятый до перезапуска.
fn sent() -> Transfer {
    Transfer {
        venue: v("bsc_dex"),
        asset: usdt(),
        network: "BEP20".into(),
        amount: d("58.84"),
        status: TransferStatus::Pending,
        venue_ref: HASH.into(),
        tx_hash: None,
        fee: None,
        updated_at: chrono::Utc::now(),
    }
}

/// База прошлого запуска: возврат сделки DEX → BingX принят, хеш известен, итог не записан.
async fn deal_before(id: &str) -> PathBuf {
    let path = dir(&format!("s633{id}"));
    let (core, _) = start_with(&path, None, vec![]).await;
    let mut x = going(id);
    (x.direction.buy_on, x.direction.sell_on, x.at, x.usdt_return) = (v("bingx"), v("bsc_dex"), v("bsc_dex"), None);
    x.sells[0].request.venue = v("bsc_dex");
    put(&mut x, UsdtReturn::Pending { amount: d("58.84"), from: v("bsc_dex"), to: v("bingx") });
    save(&core, &x).await;
    let relay = format!("{id}u");
    mark(&core, &relay, &v("bsc_dex"), d("58.84")).await;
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
async fn alive(path: &Path, fund: &str, spot: &str) -> (Core, Replay) {
    let extra = vec![
        (None, "risk.outcome_poll_s", json!(1)),
        (Some("bingx"), "transfer.max_time_s", json!(60)),
        (Some("bingx"), "venue.deposit_to_spot", json!(true)),
    ];
    let inner = Some(Inner::new(d(fund), d(spot)));
    let cex = Tape { coin: Some(Decimal::ZERO).into(), moved: moved(""), inner, ..Default::default() };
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

/// Возврат сделки после перезапуска: приход найден.
async fn returned(id: &str, fund: &str, spot: &str) -> Replay {
    let path = deal_before(id).await;
    let (core, cex) = alive(&path, fund, spot).await;
    let x = wait_deal(&core, id, ended).await;
    assert_eq!(credited(&x), d("58.69"));
    cex
}

/// Перевод вне сделки после перезапуска: приход найден, запись снята.
async fn relayed(id: &str, fund: &str, spot: &str) -> Replay {
    let path = move_before(id).await;
    let (core, cex) = alive(&path, fund, spot).await;
    for _ in 0..200 {
        if core.inner.usdt_moves.open.lock().unwrap().is_empty() {
            return cex;
        }
        round(&core);
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("{id}: приход не найден");
}

#[tokio::test]
async fn only_own_money_is_moved_after_a_restart() {
    // Чужие 100 USDT на счёте зачисления — деньги другой сделки по книге.
    let other = key("s633otherJCT");
    let theirs = Step::OnWithdrawAcc { amount: d("100"), op_id: "1".into(), at: 0 };
    fund_book::set(&other, |_| Some(theirs)).unwrap();

    let cex = returned("a1JCT", "158.69", "0").await;
    assert_eq!(moves(&cex), (vec![d("58.69")], d("100")), "переложен ровно приход");
    let cex = relayed("tu633a", "158.69", "0").await;
    assert_eq!(moves(&cex), (vec![d("58.69")], d("100")));

    // Прихода на счёте нет (переложен до перезапуска, запись книги не дошла до базы), лежат только чужие.
    let cex = returned("a2JCT", "100", "0").await;
    assert_eq!((moves(&cex), unknown("a2JCTu")), ((vec![], d("100")), true), "чужое не тронуто");
    let cex = relayed("tu633b", "100", "0").await;
    assert_eq!((moves(&cex), unknown("tu633b")), ((vec![], d("100")), true));

    // Счёт зачисления пуст, сумма уже на торговом: перекладывать нечего, тревоги нет.
    let cex = returned("a3JCT", "0", "58.69").await;
    assert_eq!((moves(&cex), unknown("a3JCTu")), ((vec![], Decimal::ZERO), false));
    fund_book::set(&other, |_| Some(Step::Done)).unwrap();
}
