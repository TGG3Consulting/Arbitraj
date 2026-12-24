//! Файл: tests/core_return_silence_624.rs
//! Что делает: решение 624 — тревога «возвраты не выяснены за срок» после перезапуска (cash_return_state/silence.rs):
//! - срок — от первого ответа площадки: пароль ввели к концу срока от запуска — лишней сводки нет;
//! - секреты заперты дольше срока — одно сообщение «введите пароль, N возвратов ждут проверки», больше не повторяется;
//! - пароль ни при чём, площадка молчит — тревога есть;
//! - площадка ответила, а приход не виден дольше срока — тревога одна.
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
use arb::storage::journal::Journal;
use replay_587_common::{Seek, Tape};
use return_624_common::{HASH, Trail, before, credited, ended, hidden_credit, mexc_row, nothing_sent, notified, tape, up, up_with};
use serde_json::json;
use sold_587_common::base::entries;
use sold_587_common::{d, deal, wait_deal};

/// Отправитель, который о выводах сделок знает; заперт — пароль не введён.
fn sender(ids: &[&str], locked: bool) -> Tape {
    let rows = ids.iter().map(|id| mexc_row(&format!("{id}u"), d("58.84"), HASH, ":1")).collect();
    Tape { seek: Seek { rows, locked: locked.into(), ..Default::default() }, ..tape("") }
}

/// Сколько тревог по событию и просьб о пароле в журнале.
async fn told(j: &Journal, n: usize) -> (usize, usize) {
    let all = notified(j, "Перевод дольше нормы", n).await;
    (all, entries(j, "core.usdt_return", "Введите пароль секретов").await.len())
}

async fn secs(n: u64) {
    tokio::time::sleep(Duration::from_secs(n)).await;
}

#[tokio::test]
async fn term_runs_from_first_answer_not_from_start() {
    let path = before("r624first", &["f1JCT"], Trail::Nothing).await;
    let (core, j, cex, dex) = up(&path, 6, (sender(&["f1JCT"], true), hidden_credit())).await;
    secs(4).await;
    cex.tape.seek.locked.store(false, Ordering::SeqCst);
    // От запуска прошло больше срока, от первого ответа — меньше.
    secs(4).await;
    assert_eq!(told(&j, 0).await, (0, 0), "лишняя сводка");
    dex.tape.seek.hold.store(false, Ordering::SeqCst);
    assert_eq!(credited(&wait_deal(&core, "f1JCT", ended).await), d("58.69"));
    assert_eq!(told(&j, 0).await, (0, 0));
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn locked_secrets_ask_for_password_once() {
    let ids = ["l1JCT", "l2JCT", "l3JCT"];
    let path = before("r624password", &ids, Trail::Nothing).await;
    let (core, j, cex, dex) = up(&path, 1, (sender(&ids, true), tape(""))).await;
    assert_eq!(told(&j, 1).await, (1, 1));
    assert_eq!(entries(&j, "core.usdt_return", "возвратов USDT ждут проверки — 3").await.len(), 1);
    secs(3).await;
    assert_eq!(told(&j, 1).await, (1, 1), "просьба — одна");
    assert!(ids.iter().all(|x| matches!(deal(&core, x).usdt_return, Some(UsdtReturn::Pending { .. }))), "срок поиска стоит");
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn silent_venue_without_password_is_told_too() {
    let path = before("r624down", &["n1JCT"], Trail::Hash).await;
    let wallet = Tape { seek: Seek { down: true.into(), ..Default::default() }, ..tape("") };
    let (_core, j, cex, dex) = up(&path, 1, (tape(""), wallet)).await;
    assert_eq!(told(&j, 1).await, (1, 0));
    assert_eq!(entries(&j, "core.usdt_return", "не выяснены за 1 с после перезапуска: n1JCT").await.len(), 1);
    secs(2).await;
    assert_eq!(told(&j, 1).await, (1, 0), "тревога — одна");
    nothing_sent([&cex, &dex]);
}

#[tokio::test]
async fn answered_but_not_credited_is_told_after_term() {
    let path = before("r624unseen", &["u1JCT"], Trail::Hash).await;
    // Срок поиска (risk.outcome_max_s) длиннее срока тревоги: «не вернулись» ещё рано.
    let set = vec![("transfer.max_time_s", json!(2)), ("risk.outcome_max_s", json!(60))];
    let (core, j, cex, dex) = up_with(&path, set, (tape(""), hidden_credit())).await;
    assert_eq!(told(&j, 1).await, (1, 0));
    dex.tape.seek.hold.store(false, Ordering::SeqCst);
    assert_eq!(credited(&wait_deal(&core, "u1JCT", ended).await), d("58.69"));
    assert_eq!(told(&j, 2).await, (2, 0), "отбой");
    nothing_sent([&cex, &dex]);
}
