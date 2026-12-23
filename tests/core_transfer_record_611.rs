//! Файл: tests/core_transfer_record_611.rs
//! Что делает: решение 611 — перевод USDT вне сделки (режим «отдельно», ручной) идёт под записью в базе (core/cash_transfer/
//! record.rs). Площадки повторяют запись (tests/replay_587_common): перевод 58.69 USDT (0x3263…0835), сеть USDT BEP20 BingX,
//! комиссия 0.15 — ушло 58.84. Остатки и пороги площадок — параметр теста.
//! - зачислен — записи нет; исход неизвестен — второй раз сам бот этой парой не переводит, пока человек не снимет запись;
//! - перевод ушёл, а итог не записался: после второго запуска — «проверьте» на экране, нового вывода нет;
//! - база не приняла запись — вывода нет;
//! - сообщение о сбое: вывод мог уйти — просьба проверить обе площадки, а не «деньги остались».
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::core, tests/{usdt_return_common, usdt277_common, replay_587_common}.

mod replay_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;
mod usdt_return_common;

use std::collections::HashMap;
use std::path::Path;
use std::str::FromStr;
use std::sync::atomic::Ordering;

use arb::core::Core;
use arb::core::cash_return::failed::todo;
use arb::core::cash_return::separate;
use arb::core::cash_transfer::record::{KIND, Open, busy};
use arb::core::op_error::OpError;
use arb::core::types::{CommandSource, ManualAction, ManualCommand, ManualRecord, RecordKind};
use arb::gateway::errors::{ErrorCode, GatewayError};
use replay_587_common::{Moved, Replay, Tape};
use rust_decimal::Decimal;
use serde_json::json;
use usdt277_common::v;
use usdt_return_common::{dir, start_with};

const HASH: &str = "0x3263576c6e5102aa5d25fcfbf93717423687652f2a6dbd04d205523318f20835";

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

/// Ядро в режиме «отдельно»: порог 10, перегон 58.84. known — площадка отвечает записанным переводом.
async fn stand(path: &Path, known: bool) -> (Core, Replay) {
    let tape = || Tape {
        coin: Some(Decimal::ZERO).into(),
        moved: known.then(|| Moved { hash: HASH.into(), credited: d("58.69") }),
        cash: d("100").into(),
        ..Default::default()
    };
    let mut extra = vec![(None, "usdt_return.mode", json!("separate"))];
    for id in ["bingx", "bsc_dex"] {
        extra.push((Some(id), "usdt_return.low_balance_usd", json!("10")));
        extra.push((Some(id), "usdt_return.amount_usd", json!("58.84")));
    }
    let start = async |set| start_with(path, None, set).await.0;
    let (core, cex, _) = stand::stand(start, extra, (tape(), tape())).await;
    (core, cex)
}

/// Сверка увидела: на бирже 100, на DEX 5 — мало.
async fn low(core: &Core) {
    let free = HashMap::from([((v("bingx"), None), d("100")), ((v("bsc_dex"), None), d("5"))]);
    separate(core, &free).await;
}

fn tried(cex: &Replay) -> usize {
    cex.tape.tried.load(Ordering::SeqCst)
}

fn rows(core: &Core) -> Vec<ManualRecord> {
    core.manual_records().into_iter().filter(|r| r.kind == RecordKind::UsdtMove).collect()
}

async fn in_base(core: &Core) -> Vec<Open> {
    arb::core::persist::load(&core.inner.deps.db, KIND).await.unwrap()
}

/// Запрос к настоящему файлу учёта.
fn sql(path: &Path, text: &str) {
    let c = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
    c.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    c.execute_batch(text).unwrap();
}

async fn press(core: &Core, action: ManualAction) -> Result<String, String> {
    let (source, by) = (CommandSource::Ui, Some("тест".into()));
    core.command(ManualCommand { action, source, by, at: chrono::Utc::now() }).await
}

#[tokio::test]
async fn credited_transfer_leaves_no_record() {
    let (core, cex) = stand(&dir("611done"), true).await;
    low(&core).await;
    assert_eq!((tried(&cex), cex.tape.withdrawn.lock().unwrap()[0].amount), (1, d("58.84")));
    assert!(rows(&core).is_empty() && in_base(&core).await.is_empty() && !busy(&core, "bingx", "bsc_dex"));
}

#[tokio::test]
async fn unknown_outcome_blocks_pair_until_checked() {
    let (core, cex) = stand(&dir("611unknown"), false).await;
    low(&core).await;
    assert_eq!(tried(&cex), 1);
    low(&core).await;
    assert_eq!(tried(&cex), 1, "второй раз сам бот не переводит");
    let r = rows(&core).remove(0);
    assert!(r.reason_full.contains("проверьте на обеих площадках"), "{}", r.reason_full);
    assert!(in_base(&core).await[0].check.is_some());
    // Обратная пара не ждёт.
    assert!(busy(&core, "bingx", "bsc_dex") && !busy(&core, "bsc_dex", "bingx"));
    let b = r.button("usdt_checked").unwrap();
    assert!(r.matches(&b.action) && b.confirm.contains("58.84"), "{}", b.confirm);
    press(&core, b.action.clone()).await.unwrap();
    assert!(rows(&core).is_empty() && in_base(&core).await.is_empty());
    assert!(press(&core, b.action.clone()).await.is_err(), "второе нажатие снимать нечего");
    low(&core).await;
    assert_eq!(tried(&cex), 2);
}

#[tokio::test]
async fn sent_but_not_recorded_asks_after_restart() {
    let path = dir("611restart");
    let (core, cex) = stand(&path, true).await;
    sql(&path, "CREATE TRIGGER stop_611 BEFORE DELETE ON core_state WHEN OLD.kind = 'usdt_open' BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END");
    low(&core).await;
    assert_eq!(tried(&cex), 1);
    assert!(in_base(&core).await[0].check.is_none(), "в базе — «идёт»");
    sql(&path, "DROP TRIGGER stop_611");
    let (next, cex) = stand(&path, true).await;
    let r = rows(&next).remove(0);
    assert!(r.reason_full.contains("перезапуск посреди перевода"), "{}", r.reason_full);
    low(&next).await;
    assert_eq!(tried(&cex), 0, "после перезапуска сам бот второй раз не переводит");
}

#[tokio::test]
async fn no_record_no_transfer() {
    let path = dir("611base");
    let (core, cex) = stand(&path, true).await;
    sql(&path, "CREATE TRIGGER stop_611 BEFORE INSERT ON core_state WHEN NEW.kind = 'usdt_open' BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END");
    low(&core).await;
    assert_eq!(tried(&cex), 0);
    assert!(rows(&core).is_empty() && !busy(&core, "bingx", "bsc_dex"));
    sql(&path, "DROP TRIGGER stop_611");
    low(&core).await;
    assert_eq!(tried(&cex), 1, "база ожила — перевод идёт");
}

#[test]
fn failure_words_follow_withdraw_unsent() {
    let (a, b) = (v("bingx"), v("bsc_dex"));
    for (code, maybe) in [
        (ErrorCode::OutcomeUnknown, true),
        (ErrorCode::BadResponse, true),
        (ErrorCode::WithdrawRejected, false),
        (ErrorCode::InsufficientBalance, false),
    ] {
        let e = OpError::from(&GatewayError::new(code, Some(a.clone()), "ответ"));
        let t = todo(&a, &b, &e);
        assert_eq!((t.contains("вывод мог уйти — проверьте"), t.contains("деньги остались")), (maybe, !maybe), "{code:?}: {t}");
    }
}
