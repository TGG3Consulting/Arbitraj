//! Файл: tests/core_transfer_refusal_611.rs
//! Что делает: решение 611 (критика) — отказы перевода USDT и их слова. Площадки повторяют запись (tests/replay_587_common),
//! суммы и пороги — параметр теста:
//! - незакрытый перевод ПОЛУЧАТЕЛЮ (с любой площадки) останавливает «отдельно»; другой кошелёк DEX — другой получатель;
//! - «пара занята» — отдельный вид отказа: «Проверено, снять» или «дождитесь», без «перегнать вручную»;
//! - задача перевода оборвалась — запись остаётся и ждёт человека;
//! - перегон сделки: кнопка — «Перегнать» её записи «USDT не вернулись», а не новый перевод вне сделки.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/{usdt_return_common, usdt277_common, replay_587_common}.

mod replay_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;
mod usdt_return_common;

use std::collections::HashMap;
use std::str::FromStr;
use std::sync::atomic::Ordering;
use std::time::Duration;

use arb::core::Core;
use arb::core::cash_return::failed::{deal_button, tell};
use arb::core::cash_return::separate;
use arb::core::cash_return_state::{Why, mark_not_returned};
use arb::core::cash_transfer::record::{Open, Refusal, guarded};
use arb::core::deal::Step;
use arb::core::ledger::save;
use arb::core::op_error::OpError;
use arb::core::types::RecordKind;
use replay_587_common::{Replay, Tape};
use rust_decimal::Decimal;
use serde_json::json;
use usdt_return_common::{dir, doge, start, start_with, wait_entries};
use usdt277_common::v;

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn open(id: &str, from: &str, to: &str) -> Open {
    Open::new(id, (from.into(), to.into()), d("58.84"), "USDT".into())
}

/// Незакрытый перевод, который ждёт человека.
fn stuck(core: &Core, id: &str, from: &str, to: &str) {
    let mut x = open(id, from, to);
    x.check = Some("исход неизвестен".into());
    core.inner.usdt_moves.open.lock().unwrap().insert(id.into(), x);
}

/// Сверка: на бирже 100, на DEX 5 при пороге 10. Возвращает: сколько раз биржу просили вывести за всё время.
async fn low(core: &Core, cex: &Replay) -> usize {
    let free = HashMap::from([((v("bingx"), None), d("100")), ((v("bsc_dex"), None), d("5"))]);
    separate(core, &free).await;
    cex.tape.tried.load(Ordering::SeqCst)
}

#[tokio::test]
async fn open_transfer_to_recipient_stops_every_donor() {
    let path = dir("611donor");
    let mut extra = vec![(None, "usdt_return.mode", json!("separate"))];
    for id in ["bingx", "bsc_dex"] {
        extra.push((Some(id), "usdt_return.low_balance_usd", json!("10")));
        extra.push((Some(id), "usdt_return.amount_usd", json!("58.84")));
    }
    let tape = || Tape { cash: d("100").into(), ..Default::default() };
    let begin = async |set| start_with(&path, None, set).await.0;
    let (core, cex, _) = stand::stand(begin, extra, (tape(), tape())).await;
    // Деньги могли уйти на DEX с другой биржи: BingX второй раз не платит.
    stuck(&core, "u1", "mexc", "bsc_dex");
    assert_eq!(low(&core, &cex).await, 0);
    // Тот же DEX, но другой кошелёк — другой держатель: не мешает.
    core.inner.usdt_moves.open.lock().unwrap().clear();
    stuck(&core, "u2", "mexc", "bsc_dex/w1");
    assert_eq!(low(&core, &cex).await, 1);
}

#[tokio::test]
async fn busy_pair_is_not_advised_to_send_again() {
    let (core, _) = start(&dir("611busy"), None).await;
    let (a, b) = (v("bingx"), v("bsc_dex"));
    stuck(&core, "u1", "bingx", "bsc_dex");
    let r = guarded(&core, open("tu1", "bingx", "bsc_dex"), None, std::future::pending()).await;
    let e = r.unwrap_err();
    assert!(matches!(&e, Refusal::Busy { id, check: Some(_) } if id == "u1"), "{e:?}");
    let text = e.words(&a, &b);
    assert!(text.contains("«Проверено, снять»"), "{text}");
    assert!(!text.contains("вручную") && !text.contains("деньги остались"), "{text}");
    let text = Refusal::Busy { id: "u1".into(), check: None }.words(&a, &b);
    assert!(text.contains("дождитесь") && !text.contains("вручную"), "{text}");
    // База не приняла запись: перевод не начат, деньги на месте — прежний совет верен.
    let text = Refusal::Failed(OpError::from("база не приняла запись".to_string())).words(&a, &b);
    assert!(text.contains("деньги остались"), "{text}");
}

#[tokio::test]
async fn aborted_task_leaves_record_for_human() {
    let (core, _) = start(&dir("611abort"), None).await;
    let c = core.clone();
    let task = tokio::spawn(async move {
        let _ = guarded(&c, open("tu2", "bingx", "bsc_dex"), None, std::future::pending()).await;
    });
    let waits = || core.inner.usdt_moves.open.lock().unwrap().get("tu2").cloned();
    for _ in 0..200 {
        if waits().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(waits().unwrap().check.is_none(), "перевод идёт");
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    let r = core.manual_records().into_iter().find(|r| r.kind == RecordKind::UsdtMove).unwrap();
    assert!(r.reason_full.contains("оборвалась"), "{}", r.reason_full);
    assert!(r.button("usdt_checked").is_some());
}

#[tokio::test]
async fn deal_transfer_failure_leads_to_deal_record() {
    let (core, j) = start(&dir("611deal"), None).await;
    let mut x = doge("d1DOGE");
    x.step = Step::Closed;
    save(&core, &x).await;
    let (from, to, sum) = (v("mexc"), v("bingx"), d("83.10"));
    mark_not_returned(&core, "d1DOGE", sum, &from, Why::unsent("отказ")).await;
    let b = deal_button(&core, "d1DOGEu", &from).unwrap();
    let rec = core.manual_records().into_iter().find(|r| r.kind == RecordKind::UsdtReturn).unwrap();
    assert_eq!(b.data, format!("usdt_retry:{}", rec.key), "та же кнопка, что у записи");
    let e = OpError::from("отказ".to_string());
    tell(&core, "d1DOGEu", (&from, &to), None, (sum, true, None), &e).await;
    let max = Duration::from_secs(5);
    let own = wait_entries(&j, "core.usdt_return", "«USDT не вернулись»", max).await;
    assert!(own[0].message.contains("«Перегнать»"), "{}", own[0].message);
    assert!(!own[0].message.contains("вручную"), "{}", own[0].message);
    tell(&core, "u9", (&from, &to), None, (sum, false, None), &e).await;
    let free = wait_entries(&j, "core.usdt_return", "перегнать вручную", max).await;
    assert_eq!(free.len(), 1, "перевод вне сделки — прежний совет");
}
