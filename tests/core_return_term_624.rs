//! Файл: tests/core_return_term_624.rs
//! Что делает: решение 624 — возврат USDT после перезапуска, когда ответ не приходит сразу:
//! - неразобранный ответ площадки — не приговор: бот спрашивает дальше; подходит несколько выводов — сразу человек;
//! - срок вышел — появляется кнопка, а бот ищет дальше, и после ещё одного запуска тоже: дошёл — запись закрыта, кнопки нет;
//! - «Перегнать»: прошлый вывод дошёл — второго нет; не доказан — уходит ровно один новый, прошлый его итог не трогает.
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

use arb::core::Core;
use arb::core::cash_return_state::doubt::token;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::deal::Deal;
use arb::core::manual_cash::usdt_records;
use arb::core::types::ManualAction;
use replay_587_common::{Replay, Seek, Tape};
use return_624_common::{
    HASH, before, credited, ended, hidden_credit, mexc_row, not_returned, nothing_sent, notified, tape, up, up_checking,
};
use sold_587_common::{d, deal, press, wait_deal};
use usdt277_common::v;

fn done(x: &Deal) -> bool {
    matches!(x.usdt_return, Some(UsdtReturn::Done { .. }))
}

/// «Не ушёл — перегнать», подтверждено дважды.
async fn again(core: &Core, id: &str) -> String {
    let not_sent = Some(token(&deal(core, id), &v("bingx")));
    press(core, ManualAction::UsdtRetry { deal_id: id.into(), not_sent }).await.unwrap()
}

/// Дошёл ли — не доказано за срок: у части кнопка.
async fn with_button(name: &str, id: &str) -> (std::path::PathBuf, Core, Replay, Replay) {
    let path = before(name, &[id], true).await;
    let (core, _, cex, dex) = up(&path, 1, (tape(""), hidden_credit())).await;
    not_returned(&wait_deal(&core, id, ended).await);
    assert_eq!(usdt_records(&core, &deal(&core, id)).len(), 1);
    (path, core, cex, dex)
}

#[tokio::test]
async fn garbled_answers_do_not_end_the_search() {
    let path = before("r624garbled", &["g1JCT"], false).await;
    let rows = vec![mexc_row("g1JCTu", d("58.84"), HASH, ":1")];
    let sender = Tape { seek: Seek { rows, garbled: 2.into(), ..Default::default() }, ..tape("") };
    let (core, _, cex, dex) = up(&path, 60, (sender, tape(""))).await;
    assert_eq!(credited(&wait_deal(&core, "g1JCT", ended).await), d("58.69"));
    assert_eq!(cex.tape.seek.sought.lock().unwrap().len(), 3);
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn two_matching_payouts_go_to_human_at_once() {
    let path = before("r624two", &["t2JCT"], false).await;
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
    let (path, core, ..) = with_button("r624after", "a1JCT").await;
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

#[tokio::test]
async fn button_checks_the_first_payout_before_a_second() {
    let (_, core, cex, dex) = with_button("r624press", "p1JCT").await;
    dex.tape.seek.hold.store(false, Ordering::SeqCst);
    let said = again(&core, "p1JCT").await;
    assert!(said.contains("второй перевод не нужен"), "{said}");
    assert_eq!(credited(&deal(&core, "p1JCT")), d("58.69"));
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn pressed_first_then_found_sends_once() {
    let (path, core, ..) = with_button("r624race", "r1JCT").await;
    drop(core);
    let (core, _, cex, dex) = up_checking(&path, 60, (tape(""), hidden_credit())).await;
    let said = again(&core, "r1JCT").await;
    assert!(said.contains("запущен"), "{said}");
    // Новый вывод идёт, прошлый «нашёлся»: часть уже другой попытки — итог даёт только она.
    tokio::time::sleep(Duration::from_secs(2)).await;
    dex.tape.seek.hold.store(false, Ordering::SeqCst);
    let x = wait_deal(&core, "r1JCT", done).await;
    assert_eq!((credited(&x), cex.tape.withdrawn.lock().unwrap().len()), (d("58.69"), 1));
    assert!(!x.timeline.iter().any(|(_, t)| t.contains("выяснено после перезапуска")), "{:?}", x.timeline.last());
}
