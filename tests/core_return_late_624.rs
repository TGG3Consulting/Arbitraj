//! Файл: tests/core_return_late_624.rs
//! Что делает: решение 624 — возврат USDT без перезапуска:
//! - хеш отправителя с хвостом «:N» не мешает зачислению; прочие виды хешей не меняются;
//! - идёт дольше transfer.max_time_s — одна тревога по сделке, даже когда монета уже в карантине, и отбой, когда дошёл.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/return_624_common (данные — там).

mod receipts_common;
mod replay_587_common;
mod return_624_common;
mod sold_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;

use std::sync::atomic::Ordering;
use std::time::Duration;

use arb::core::cash_return_state::UsdtReturn;
use arb::core::credit_watch::norm;
use arb::core::ledger::save;
use arb::core::quarantine;
use arb::core::types::ManualAction;
use arb::gateway::tx_hash::clean;
use return_624_common::{HASH, credited, ended, going, hidden_credit, notified, tape, up};
use sold_587_common::base::{dir, entries};
use sold_587_common::{d, jct, press, sold_manually, wait_deal};
use usdt277_common::{usdt, v};

#[test]
fn only_numeric_tail_is_cut() {
    assert_eq!(clean(&format!("{HASH}:96")), HASH);
    assert_eq!((clean("null"), clean(" ")), (String::new(), String::new()));
    for kept in [HASH, "3263576c", "abc:def", ":1", "abc:", "хеш@кошелёк", ""] {
        assert_eq!(clean(kept), kept);
    }
    // Сверка хеша отправителя с пришедшей транзакцией у перевода монеты (core/transfer_chain_hash.rs).
    assert_eq!(norm(&format!("{HASH}:1")), norm(&HASH.to_uppercase().replace("0X", "0x")));
}

#[tokio::test]
async fn tail_in_senders_hash_does_not_stop_the_return() {
    let (core, _, cex, _) = up(&dir("r624tail"), 60, (tape(":1"), tape(""))).await;
    // Бот продал на BingX на 40 USDT (комиссия 0.04), остаток там же продал человек: 40 − 0.04 + 18.88 = 58.84.
    let mut x = jct("t1JCT");
    (x.direction.buy_on, x.direction.sell_on, x.at) = (v("bsc_dex"), v("bingx"), v("bingx"));
    x.sells[0].request.venue = v("bingx");
    (x.sells[0].filled_qty, x.sells[0].avg_price) = (d("4000"), d("0.01"));
    x.sells[0].fees[0].amount = d("0.04");
    (x.proceeds, x.invested, x.qty) = (d("40"), d("60"), d("1888"));
    save(&core, &x).await;
    sold_manually(&core, "t1JCT", "18.88").await.unwrap();
    assert_eq!(credited(&wait_deal(&core, "t1JCT", ended).await), d("58.69"));
    assert_eq!(cex.tape.withdrawn.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn slow_return_alarms_once_even_in_quarantine_and_clears() {
    let (core, j, cex, dex) = up(&dir("r624slow"), 1, (tape(":1"), hidden_credit())).await;
    quarantine::set(&core, &usdt(), Some("чужая: перевод USDT идёт".into()));
    let mut x = going("s1JCT");
    x.usdt_return = Some(UsdtReturn::NotReturned {
        result_at_failure: None,
        amount: d("58.84"),
        at: v("bingx"),
        why: "отказ площадки".into(),
        maybe_sent: Some(false),
        cur: None,
        no: None,
    });
    save(&core, &x).await;
    press(&core, ManualAction::UsdtRetry { deal_id: "s1JCT".into(), not_sent: None, small: false }).await.unwrap();
    assert_eq!(notified(&j, "Перевод дольше нормы", 1).await, 1);
    assert_eq!(entries(&j, "core.usdt_return", "s1JCT: возврат 58.84 USDT bingx → bsc_dex идёт дольше 1 с").await.len(), 1);
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(notified(&j, "Перевод дольше нормы", 1).await, 1, "одна тревога на сделку");
    dex.tape.seek.hold.store(false, Ordering::SeqCst);
    assert_eq!(credited(&wait_deal(&core, "s1JCT", ended).await), d("58.69"));
    assert_eq!(notified(&j, "Перевод дольше нормы", 2).await, 2, "отбой");
    assert_eq!(cex.tape.withdrawn.lock().unwrap().len(), 1);
}
