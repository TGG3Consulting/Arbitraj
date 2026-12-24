//! Файл: tests/core_ledger_alarm_613.rs
//! Что проверяет: решение 613 (п. 1) — тревога «файл учёта не пишется» (core/reconcile/ledger_alarm.rs). Настоящее ядро и
//! ledger.sqlite; писатель занят заданием теста, которое ждёт отмашки:
//! - ответа нет дольше ledger.reconcile_interval_s — одна тревога, сколько бы кругов ни прошло; круги сверки идут дальше;
//! - писатель отпущен — один отбой; новый случай — новая тревога;
//! - база отказывает в записи — та же тревога.
//!
//! Площадки повторяют запись без балансов (tests/replay_587_common): по строкам «круг N из M» видно, что сверка идёт.
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{usdt_return_common, usdt277_common, replay_587_common}.

mod replay_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;
mod usdt_return_common;

use std::path::Path;
use std::sync::mpsc::{Sender, channel};
use std::time::Duration;

use arb::core::Core;
use arb::storage::journal::{Entry, Journal, Level};
use replay_587_common::Tape;
use serde_json::json;
use usdt_return_common::{dir, start_with, wait_entries};

const KIND: &str = "core.ledger_stuck";
const LONG: Duration = Duration::from_secs(20);

/// Ядро: сверка раз в секунду, расхождение ждёт сто кругов (пауз и записей учёта от сверки нет).
async fn core(path: &Path) -> (Core, Journal) {
    let extra = vec![
        (None, "ledger.reconcile_interval_s", json!(1)),
        (None, "ledger.reconcile_confirm_rounds", json!(100)),
    ];
    let mut journal = None;
    let start = async |set| {
        let (core, j) = start_with(path, None, set).await;
        journal = Some(j);
        core
    };
    let (core, _, _) = stand::stand(start, extra, (Tape::default(), Tape::default())).await;
    (core, journal.unwrap())
}

/// Занимает писателя до отмашки.
fn hang(core: &Core) -> Sender<()> {
    let (go, wait) = channel::<()>();
    core.inner.deps.db.ledger().write_nowait("тест 613", move |_| {
        let _ = wait.recv();
        Ok(())
    });
    go
}

async fn rounds(j: &Journal) -> usize {
    usdt_return_common::entries(j, "core.reconcile", "Расхождение bingx").await.len()
}

async fn wait_count(j: &Journal, part: &str, n: usize) -> Vec<Entry> {
    for _ in 0..200 {
        let got = usdt_return_common::entries(j, KIND, part).await;
        if got.len() >= n {
            return got;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    panic!("не дождались {n} × «{part}»");
}

#[tokio::test]
async fn hung_ledger_alarms_once_and_does_not_hold_reconcile() {
    let (core, j) = core(&dir("613hang")).await;
    let go = hang(&core);
    let first = wait_count(&j, "нет ответа на запись дольше 1 с", 1).await;
    assert_eq!(first[0].level, Level::Error);
    let before = rounds(&j).await;
    tokio::time::sleep(Duration::from_secs(4)).await;
    assert!(rounds(&j).await >= before + 2, "сверка идёт, пока база молчит");
    assert_eq!(wait_count(&j, "нет ответа", 1).await.len(), 1, "одна тревога на случай");
    drop(go);
    assert_eq!(wait_entries(&j, KIND, "снова пишется", LONG).await.len(), 1);
    let go = hang(&core);
    wait_count(&j, "нет ответа", 2).await;
    drop(go);
    wait_count(&j, "снова пишется", 2).await;
}

#[tokio::test]
async fn refused_write_is_the_same_alarm() {
    let path = dir("613refuse");
    let (_core, j) = core(&path).await;
    let sql = |text: &str| {
        let c = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        c.execute_batch(text).unwrap();
    };
    let when = "ON meta WHEN NEW.key = 'write_check' BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END";
    sql(&format!("CREATE TRIGGER a613 BEFORE INSERT {when}; CREATE TRIGGER b613 BEFORE UPDATE {when};"));
    wait_count(&j, "база отказала в записи", 1).await;
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert_eq!(wait_count(&j, "база отказала", 1).await.len(), 1, "одна тревога на случай");
    sql("DROP TRIGGER a613; DROP TRIGGER b613;");
    wait_count(&j, "снова пишется", 1).await;
}
