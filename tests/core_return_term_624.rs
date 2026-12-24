//! Файл: tests/core_return_term_624.rs
//! Что делает: решение 624 — возврат USDT после перезапуска, когда ответ не приходит сразу:
//! - неразобранный ответ площадки — не приговор: бот спрашивает дальше; подходит несколько выводов — сразу человек;
//! - срок вышел — появляется кнопка, а бот ищет дальше, и после ещё одного запуска тоже: дошёл — запись закрыта, кнопки нет;
//! - transfer.max_time_s не задан, а секреты заперты — просьба ввести пароль всё равно есть (срок — risk.outcome_max_s).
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
use arb::core::deal::Deal;
use arb::core::manual_cash::usdt_records;
use replay_587_common::{Seek, Tape};
use return_624_common::{
    HASH, Trail, before, credited, ended, hidden_credit, mexc_row, not_returned, nothing_sent, notified, tape, up,
    up_checking, up_with,
};
use serde_json::json;
use sold_587_common::{d, deal, wait_deal};

fn done(x: &Deal) -> bool {
    matches!(x.usdt_return, Some(UsdtReturn::Done { .. }))
}

#[tokio::test]
async fn silent_venue_is_told_without_transfer_term() {
    let path = before("r624term", &["m1JCT"], Trail::Nothing).await;
    let rows = vec![mexc_row("m1JCTu", d("58.84"), HASH, "")];
    let sender = Tape { seek: Seek { rows, locked: true.into(), ..Default::default() }, ..tape("") };
    let (core, j, cex, dex) = up_with(&path, vec![("risk.outcome_max_s", json!(1))], (sender, tape(""))).await;
    assert_eq!(notified(&j, "Перевод дольше нормы", 1).await, 1);
    assert!(matches!(deal(&core, "m1JCT").usdt_return, Some(UsdtReturn::Pending { .. })), "срок поиска стоит");
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn garbled_answers_do_not_end_the_search() {
    let path = before("r624garbled", &["g1JCT"], Trail::Nothing).await;
    let rows = vec![mexc_row("g1JCTu", d("58.84"), HASH, ":1")];
    let sender = Tape { seek: Seek { rows, garbled: 2.into(), ..Default::default() }, ..tape("") };
    let (core, _, cex, dex) = up(&path, 60, (sender, tape(""))).await;
    assert_eq!(credited(&wait_deal(&core, "g1JCT", ended).await), d("58.69"));
    assert_eq!(cex.tape.seek.sought.lock().unwrap().len(), 3);
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn two_matching_payouts_go_to_human_at_once() {
    let path = before("r624two", &["t2JCT"], Trail::Nothing).await;
    let mut other = mexc_row("t2JCTu", d("58.84"), HASH, ":2");
    other["id"] = "id-other".into();
    let rows = vec![mexc_row("t2JCTu", d("58.84"), HASH, ":1"), other];
    let sender = Tape { seek: Seek { rows, ..Default::default() }, ..tape("") };
    let (core, _, cex, dex) = up_checking(&path, 60, (sender, tape(""))).await;
    let why = not_returned(&wait_deal(&core, "t2JCT", ended).await);
    assert!(why.contains("подходит выводов: 2"), "{why}");
    tokio::time::sleep(Duration::from_secs(2)).await;
    assert_eq!(cex.tape.seek.sought.lock().unwrap().len(), 1, "спрашивать дальше незачем");
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn late_answer_closes_the_record_even_after_another_start() {
    let path = before("r624after", &["a1JCT"], Trail::Hash).await;
    let (core, ..) = up(&path, 1, (tape(""), hidden_credit())).await;
    not_returned(&wait_deal(&core, "a1JCT", ended).await);
    drop(core);
    let (core, j, cex, dex) = up_checking(&path, 1, (tape(""), hidden_credit())).await;
    tokio::time::sleep(Duration::from_secs(2)).await;
    not_returned(&deal(&core, "a1JCT"));
    dex.tape.seek.hold.store(false, Ordering::SeqCst);
    let x = wait_deal(&core, "a1JCT", done).await;
    assert_eq!(credited(&x), d("58.69"));
    assert!(usdt_records(&core, &x).is_empty(), "кнопка снята");
    assert_eq!(notified(&j, "USDT перегнаны", 1).await, 1);
    nothing_sent([&cex, &dex]);
}
