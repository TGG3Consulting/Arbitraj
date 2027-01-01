//! Файл: tests/core_return_press_624.rs
//! Что делает: решение 624 — «Не ушёл — перегнать» у возврата, чей прошлый вывод площадка приняла (core/cash_return_state/restart/
//! press.rs). Пока принятый вывод не выяснен, второго нет:
//! - нет связи, хеш есть, а прихода нет, ответ о выводе не разобран — отказ, вывода нет; прошлый нашёлся — запись закрыта сама;
//! - подходят два вывода — деньги уже ушли, третьего нет;
//! - прошлый дошёл — запись закрыта этой кнопкой;
//! - прошлый отклонён или площадка искать не умеет — как раньше: после двух подтверждений уходит один новый.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/return_624_common (данные — там).

mod receipts_common;
mod replay_587_common;
mod return_624_common;
mod sold_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::time::Duration;

use arb::core::Core;
use arb::core::cash_accepted::new_attempt;
use arb::core::cash_return_state::UsdtReturn;
use arb::core::cash_return_state::doubt::token;
use arb::core::deal::Deal;
use arb::core::manual_cash::usdt_records;
use arb::core::types::ManualAction;
use replay_587_common::shop::Status;
use replay_587_common::{Replay, Seek, Tape};
use return_624_common::{
    HASH, Trail, before, credited, ended, hidden_credit, mexc_row, not_returned, nothing_sent, tape, up, up_checking,
};
use sold_587_common::{d, deal, press, wait_deal};
use usdt277_common::v;

fn done(x: &Deal) -> bool {
    matches!(x.usdt_return, Some(UsdtReturn::Done { .. }))
}

/// Кнопка, подтверждённая дважды.
async fn again(core: &Core, id: &str) -> Result<String, String> {
    let not_sent = Some(token(&deal(core, id), &v("bingx")));
    press(core, ManualAction::UsdtRetry { deal_id: id.into(), not_sent, small: false }).await
}

/// Дошёл ли — не доказано за срок: у части кнопка.
async fn with_button(name: &str, id: &str, trail: Trail) -> (PathBuf, Core, Replay, Replay) {
    let path = before(name, &[id], trail).await;
    let (core, _, cex, dex) = up(&path, 1, (tape(""), hidden_credit())).await;
    let x = wait_deal(&core, id, ended).await;
    assert!(matches!(x.usdt_return, Some(UsdtReturn::NotReturned { .. })), "{:?}", x.usdt_return);
    assert_eq!(usdt_records(&core, &x).len(), 1);
    (path, core, cex, dex)
}

/// Отказ: вывода нет, запись с кнопками на месте.
async fn refused(core: &Core, id: &str, venues: [&Replay; 2]) {
    let why = again(core, id).await.unwrap_err();
    assert!(why.contains("не выяснен") && why.contains("второй перевод не отправлен"), "{why}");
    tokio::time::sleep(Duration::from_secs(1)).await;
    not_returned(&deal(core, id));
    assert_eq!(deal(core, id).usdt_accepted.len(), 1, "прошлый вывод не забыт");
    nothing_sent(venues);
}

#[tokio::test]
async fn hash_without_credit_and_lost_connection_refuse() {
    let (_, core, cex, dex) = with_button("r624p1", "p1JCT", Trail::Hash).await;
    refused(&core, "p1JCT", [&cex, &dex]).await;
    dex.tape.seek.down.store(true, Ordering::SeqCst);
    dex.tape.seek.hold.store(false, Ordering::SeqCst);
    refused(&core, "p1JCT", [&cex, &dex]).await;
    // Связь вернулась, приход виден: та же кнопка закрывает запись, второго вывода нет.
    dex.tape.seek.down.store(false, Ordering::SeqCst);
    let said = again(&core, "p1JCT").await.unwrap();
    assert!(said.contains("второй перевод не нужен"), "{said}");
    assert_eq!(credited(&deal(&core, "p1JCT")), d("58.69"));
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn credited_but_record_changed_meanwhile_never_sends() {
    let (_, core, cex, dex) = with_button("r624p7", "p7JCT", Trail::Hash).await;
    dex.tape.seek.hold.store(false, Ordering::SeqCst);
    dex.tape.seek.delay_ms.store(1000, Ordering::SeqCst);
    let c = core.clone();
    let pressed = tokio::spawn(async move { again(&c, "p7JCT").await });
    tokio::time::sleep(Duration::from_millis(400)).await;
    // Пока получатель отвечает, запись о принятом выводе снял другой путь: закрывать нечего, а кнопка на месте.
    if let Some(d) = core.inner.deals.lock().unwrap().get_mut("p7JCT") {
        new_attempt(d, &v("bingx"));
    }
    let why = pressed.await.unwrap().unwrap_err();
    assert!(why.contains("запись не закрылась") && why.contains("второй перевод не отправлен"), "{why}");
    tokio::time::sleep(Duration::from_secs(1)).await;
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn failed_write_while_closing_never_sends() {
    let (path, core, cex, dex) = with_button("r624p8", "p8JCT", Trail::Hash).await;
    let c = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    c.execute_batch(
        "CREATE TRIGGER stop_624 BEFORE INSERT ON core_state WHEN NEW.kind = 'deal' AND NEW.id = 'p8JCT'
         BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END",
    )
    .unwrap();
    dex.tape.seek.hold.store(false, Ordering::SeqCst);
    let said = again(&core, "p8JCT").await.unwrap();
    assert!(said.contains("второй перевод не нужен"), "{said}");
    assert!(done(&deal(&core, "p8JCT")), "в памяти часть закрыта");
    let more = again(&core, "p8JCT").await.unwrap();
    assert!(more.contains("проигнорирована"), "{more}");
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn unread_status_of_known_payout_refuses() {
    // ID вывода записан, а ответ площадки о нём не разобран («в записи нет»).
    let (_, core, cex, dex) = with_button("r624p2", "p2JCT", Trail::Id).await;
    refused(&core, "p2JCT", [&cex, &dex]).await;
}

#[tokio::test]
async fn pressed_first_then_found_never_sends() {
    let (path, core, ..) = with_button("r624p3", "p3JCT", Trail::Hash).await;
    drop(core);
    let (core, _, cex, dex) = up_checking(&path, 60, (tape(""), hidden_credit())).await;
    refused(&core, "p3JCT", [&cex, &dex]).await;
    dex.tape.seek.hold.store(false, Ordering::SeqCst);
    assert_eq!(credited(&wait_deal(&core, "p3JCT", done).await), d("58.69"));
    let late = again(&core, "p3JCT").await.unwrap();
    assert!(late.contains("проигнорирована"), "{late}");
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn two_matching_payouts_never_make_a_third() {
    let path = before("r624p6", &["p6JCT"], Trail::Nothing).await;
    let mut other = mexc_row("p6JCTu", d("58.84"), HASH, ":2");
    other["id"] = "id-other".into();
    let rows = vec![mexc_row("p6JCTu", d("58.84"), HASH, ":1"), other];
    let sender = Tape { seek: Seek { rows, ..Default::default() }, ..tape("") };
    let (core, _, cex, dex) = up(&path, 60, (sender, tape(""))).await;
    not_returned(&wait_deal(&core, "p6JCT", ended).await);
    let why = again(&core, "p6JCT").await.unwrap_err();
    assert!(why.contains("подходит выводов: 2"), "{why}");
    refused(&core, "p6JCT", [&cex, &dex]).await;
}

#[tokio::test]
async fn rejected_payout_may_be_sent_again() {
    let (path, core, ..) = with_button("r624p4", "p4JCT", Trail::Id).await;
    drop(core);
    let (core, _, cex, _) = up_checking(&path, 60, (Tape { status: Status::Rejected.into(), ..tape("") }, tape(""))).await;
    let gone = |x: &Deal| x.usdt_accepted.is_empty();
    let x = wait_deal(&core, "p4JCT", gone).await;
    assert!(gone(&x) && x.timeline.iter().any(|(_, t)| t.contains("не ушёл")), "{:?}", x.timeline.last());
    again(&core, "p4JCT").await.unwrap();
    wait_deal(&core, "p4JCT", |_| cex.tape.tried.load(Ordering::SeqCst) == 1).await;
    assert_eq!(cex.tape.tried.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn venue_that_cannot_search_leaves_it_to_human() {
    let (_, core, cex, dex) = with_button("r624p5", "p5JCT", Trail::Nothing).await;
    dex.tape.seek.hold.store(false, Ordering::SeqCst);
    let one = press(&core, ManualAction::UsdtRetry { deal_id: "p5JCT".into(), not_sent: None, small: false }).await;
    assert!(one.unwrap_err().contains("второй раз"), "подтверждений — два");
    again(&core, "p5JCT").await.unwrap();
    assert_eq!(credited(&wait_deal(&core, "p5JCT", done).await), d("58.69"));
    assert_eq!(cex.tape.withdrawn.lock().unwrap().len(), 1);
}
