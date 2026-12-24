//! Файл: tests/core_transfer_find_613.rs
//! Что проверяет: решение 613 (п. 4) — перевод USDT вне сделки, чей итог не записан, бот находит сам (core/cash_transfer/
//! find.rs). Площадки повторяют запись (tests/replay_587_common): перевод 58.69 USDT (0x3263…0835), сеть USDT BEP20 BingX,
//! ушло 58.84; остатки и пороги — параметр теста.
//! - перезапуск после отправки: по хешу из записи — зачислено, запись снята, нового вывода нет;
//! - записан только ID вывода — хеш берётся у отправителя, дальше так же;
//! - вывод отклонён после принятия — причина в записи, снимает человек;
//! - следа нет — ждёт человека, как раньше.
//!
//! Кто вызывает: cargo test. От чего зависит: arb::core, tests/{usdt_return_common, usdt277_common, replay_587_common}.

mod replay_587_common;
#[path = "replay_587_common/stand.rs"]
mod stand;
mod usdt277_common;
mod usdt_return_common;

use std::collections::HashMap;
use std::path::Path;
use std::str::FromStr;
use std::sync::atomic::Ordering;
use std::time::Duration;

use arb::core::Core;
use arb::core::cash_return::separate;
use arb::core::cash_transfer::clue::Clue;
use arb::core::cash_transfer::find::round;
use arb::core::cash_transfer::record::{KIND, Open, incoming};
use arb::core::types::{ManualRecord, RecordKind, Transfer, TransferStatus, WithdrawRequest};
use arb::storage::journal::Journal;
use replay_587_common::shop::Status;
use replay_587_common::{Moved, Replay, Tape};
use rust_decimal::Decimal;
use serde_json::json;
use usdt_return_common::{dir, start_with, wait_entries};
use usdt277_common::{usdt, v};

const HASH: &str = "0x3263576c6e5102aa5d25fcfbf93717423687652f2a6dbd04d205523318f20835";
const LONG: Duration = Duration::from_secs(10);

fn d(s: &str) -> Decimal {
    Decimal::from_str(s).unwrap()
}

fn tape(rejected: bool) -> Tape {
    Tape {
        coin: Some(Decimal::ZERO).into(),
        moved: Some(Moved { hash: HASH.into(), credited: d("58.69") }),
        cash: d("100").into(),
        status: if rejected { Status::Rejected } else { Status::Sent }.into(),
        ..Default::default()
    }
}

/// Ядро в режиме «отдельно»: порог 10, перегон 58.84.
async fn stand(path: &Path, rejected: bool) -> (Core, Replay, Journal) {
    let mut extra = vec![(None, "usdt_return.mode", json!("separate"))];
    for id in ["bingx", "bsc_dex"] {
        extra.push((Some(id), "usdt_return.low_balance_usd", json!("10")));
        extra.push((Some(id), "usdt_return.amount_usd", json!("58.84")));
    }
    let mut journal = None;
    let start = async |set| {
        let (core, j) = start_with(path, None, set).await;
        journal = Some(j);
        core
    };
    let (core, cex, _) = stand::stand(start, extra, (tape(rejected), tape(false))).await;
    (core, cex, journal.unwrap())
}

fn rows(core: &Core) -> Vec<ManualRecord> {
    core.manual_records().into_iter().filter(|r| r.kind == RecordKind::UsdtMove).collect()
}

async fn in_base(core: &Core) -> Vec<Open> {
    arb::core::persist::load(&core.inner.deps.db, KIND).await.unwrap()
}

/// Запись «ждёт человека» с этим следом (sent — ID вывода).
fn waiting(core: &Core, sent: bool) {
    let mut x = Open::new("u613", ("bingx".into(), "bsc_dex".into()), d("58.84"), "USDT".into());
    x.check = Some("перезапуск посреди перевода".into());
    if sent {
        let t = Transfer {
            venue: v("bingx"),
            asset: usdt(),
            network: "BEP20".into(),
            amount: d("58.84"),
            status: TransferStatus::Pending,
            venue_ref: "w587".into(),
            tx_hash: None,
            fee: None,
            updated_at: chrono::Utc::now(),
        };
        x.clue = Clue { coins: Some(Box::new((usdt(), usdt()))), sent: Some(Box::new(t)), ..Default::default() };
    }
    core.inner.usdt_moves.open.lock().unwrap().insert(x.id.clone(), x);
}

/// Вывод, который площадка помнит.
fn remembers(cex: &Replay) {
    let req = WithdrawRequest {
        venue: v("bingx"),
        asset: usdt(),
        network: "BEP20".into(),
        address: "0x7f179f0808d7c43f750d154e026c07c069ae97ba".into(),
        amount: d("58.84"),
        deal_id: "u613".into(),
    };
    cex.tape.withdrawn.lock().unwrap().push(req);
}

#[tokio::test]
async fn restarted_transfer_is_found_by_hash() {
    let path = dir("613hash");
    let sql = |text: &str| {
        let c = rusqlite::Connection::open(path.join("ledger.sqlite")).unwrap();
        c.busy_timeout(Duration::from_secs(5)).unwrap();
        c.execute_batch(text).unwrap();
    };
    let (core, cex, _) = stand(&path, false).await;
    sql("CREATE TRIGGER stop_613 BEFORE DELETE ON core_state WHEN OLD.kind = 'usdt_open' BEGIN SELECT RAISE(ABORT, 'диск не пишет'); END");
    let free = HashMap::from([((v("bingx"), None), d("100")), ((v("bsc_dex"), None), d("5"))]);
    separate(&core, &free).await;
    assert_eq!(cex.tape.tried.load(Ordering::SeqCst), 1);
    assert_eq!(in_base(&core).await[0].clue.tx.as_deref(), Some(HASH), "хеш — в базе");
    sql("DROP TRIGGER stop_613");
    let (next, cex, j) = stand(&path, false).await;
    let r = rows(&next).remove(0);
    assert!(r.text.contains("бот сам ищет зачисление"), "{}", r.text);
    round(&next);
    let line = wait_entries(&j, "core.usdt_transfer", "бот нашёл зачисление", LONG).await;
    assert!(line[0].message.contains("58.69") && line[0].message.contains(HASH), "{}", line[0].message);
    assert!(rows(&next).is_empty() && in_base(&next).await.is_empty() && !incoming(&next, "bsc_dex"));
    assert_eq!(cex.tape.tried.load(Ordering::SeqCst), 0, "нового вывода нет");
}

#[tokio::test]
async fn withdrawal_id_is_enough() {
    let (core, cex, j) = stand(&dir("613id"), false).await;
    remembers(&cex);
    waiting(&core, true);
    round(&core);
    assert_eq!(wait_entries(&j, "core.usdt_transfer", "бот нашёл зачисление", LONG).await.len(), 1);
    assert!(rows(&core).is_empty());
}

#[tokio::test]
async fn rejected_withdrawal_is_left_to_the_human() {
    let (core, cex, _) = stand(&dir("613back"), true).await;
    remembers(&cex);
    waiting(&core, true);
    round(&core);
    for _ in 0..200 {
        if rows(&core)[0].reason_full.contains("отклонён") {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let r = rows(&core).remove(0);
    assert!(r.reason_full.contains("вывод w587 отклонён"), "{}", r.reason_full);
    assert!(r.button("usdt_checked").is_some() && !r.text.contains("бот сам ищет"), "{}", r.text);
}

#[tokio::test]
async fn no_evidence_means_a_human() {
    let (core, _, j) = stand(&dir("613none"), false).await;
    waiting(&core, false);
    round(&core);
    let found = wait_entries(&j, "core.usdt_transfer", "бот нашёл", Duration::from_secs(1)).await;
    assert!(found.is_empty() && rows(&core).len() == 1, "не доказано — ждёт человека");
}
