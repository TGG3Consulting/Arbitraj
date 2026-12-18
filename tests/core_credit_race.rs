//! Файл: tests/core_credit_race.rs
//! Что делает: решение 516 — гонка «ответ отправителя ↔ доказанный приход» (core/transfer_race.rs) на выгрузке сервера
//! 11.12.2026 (tests/data/credit_race_2026-12-11/): сделки QNTB‑1 (20261211143055128QNTB) и QNTB‑2
//! (20261211143058895QNTB), binance → bsc_dex, общая очередь истории выводов Binance 6 с.
//! - тесты 1, 2: запрос статуса стоит в очереди Binance, приходит поступление из записанной квитанции → Chain сразу,
//!   неначатый запрос удалён (к площадке не ушёл); по записи ответ Binance пришёл на 15 911 / 5 248 мс позже события;
//! - тест 3 (решение 418): два ожидания той же суммы → досрочного зачисления нет, ждём записанный ответ (Sent, хеш);
//! - тест 6 (I6): ответ «отклонён» и пробуждение готовы одновременно → побеждает ответ (biased), зачисления нет. Отказа
//!   в записи 11.12 нет: статус записанного ответа QNTB‑1 заменён на 3 (отклонён по таблице Withdraw History).
//!
//! Квитанция для адресного зачисления не проверяется (indexed = нет): её чтение с узла — тест inflows в TASKS.md.
//! Кто вызывает: cargo test. От чего зависит: tests/credit_race_common, arb::core (transfer_race, credit_event).

mod credit_race_common;

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use chrono::{Duration, Utc};
use futures_util::poll;
use tokio::sync::Notify;

use arb::core::credit_event;
use arb::core::transfer_race::{Proof, Race, race};
use arb::core::types::TransferStatus;
use arb::gateway::contract::DepositClaim;
use arb::gateway::errors::ErrorCode;
use credit_race_common::*;

const QNTB1: &str = "w99945648220261211143055128QNTB";
const QNTB2: &str = "w99946028720261211143058895QNTB";

/// Время записи журнала (мс эпохи) по id строки.
fn journal_ms(id: i64) -> i64 {
    let r = lines("journal.jsonl")
        .into_iter()
        .find(|r| r["id"] == id)
        .unwrap();
    chrono::DateTime::parse_from_rfc3339(r["at"].as_str().unwrap())
        .unwrap()
        .timestamp_millis()
}

/// Итог гонки одной сделки. `tickets` — сколько ожиданий той же суммы; `release` — выдать ли записанный ответ сразу
/// после события; `rec` — записанный ответ (может быть изменён тестом). Возвращает: итог и число ушедших запросов.
async fn run(
    name: &str,
    prefix: &str,
    tickets: usize,
    release: bool,
    rec: serde_json::Value,
) -> (Race, usize) {
    let core = start(name).await;
    let (hash, asset, amount) = receipt(prefix);
    let since = Utc::now() - Duration::seconds(1);
    let all: Vec<_> = (0..tickets)
        .map(|i| ticket(&core, &format!("d{i}"), &asset, amount, since))
        .collect();
    let mut created = created_with(&rec, TransferStatus::Pending);
    created.tx_hash = None;
    let replay = Arc::new(Replay {
        rec,
        gate: Notify::new(),
        sent: AtomicUsize::new(0),
    });
    let gw = shared(&replay);
    let claim = DepositClaim {
        sender: venue("binance"),
        withdrawal_id: created.venue_ref.clone(),
        deal: "d0".into(),
        expected: None,
    };
    let (from, to) = (venue("binance"), venue("bsc_dex"));
    let p = Proof::new(
        &core,
        false,
        ("d0", &from, &to, &asset),
        ("BSC", "BSC", amount, since, None),
        (false, &gw, &asset, &claim),
    );
    let t = &all[0];
    let r = race(&gw, &created, &t.wake, &p, Some(t));
    tokio::pin!(r);
    assert!(
        poll!(&mut r).is_pending(),
        "запрос в очереди, прихода ещё нет"
    );
    credit_event::on_change(&core, deposit(&hash, &asset, amount)).await;
    if release {
        replay.gate.notify_one();
    }
    let out = r.await;
    (out, replay.sent.load(Ordering::SeqCst))
}

#[tokio::test]
async fn tests_1_2_chain_beats_queued_binance_request() {
    for (order, prefix, event_id, credited_id) in [
        (QNTB1, "0x0696", 36376395, 36376715),
        (QNTB2, "0xb779", 36376740, 36376848),
    ] {
        let recs = history(order);
        let with_hash = recs.iter().find(|(_, r)| r["txId"].is_string()).unwrap();
        // Факт записи: ответ Binance с хешем (QNTB‑1 — transfer_sent; QNTB‑2 — зачисление по блокчейну) — позже события.
        let late = journal_ms(credited_id) - journal_ms(event_id);
        assert!(
            late > 5_000,
            "{order}: в записи ответ пришёл позже события на {late} мс"
        );
        let (out, sent) = run(order, prefix, 1, false, with_hash.1.clone()).await;
        let Race::Chain(hit, handed) = out else {
            panic!("{order}: ожидалось зачисление по приходу")
        };
        assert!(hit.tx_hash.as_deref().unwrap().starts_with(prefix));
        assert!(handed.is_none(), "{order}: неначатый запрос удалён");
        assert_eq!(sent, 0, "{order}: запрос к Binance не ушёл");
    }
}

#[tokio::test]
async fn test_3_two_waits_same_amount_wait_for_sender() {
    let rec = history(QNTB1)
        .into_iter()
        .find(|(_, r)| r["status"] == 6)
        .unwrap()
        .1;
    let (out, sent) = run("t3", "0x0696", 2, true, rec).await;
    let Race::Polled(Ok(t), _) = out else {
        panic!("решение 418: только ответ отправителя")
    };
    assert_eq!(t.status, TransferStatus::Sent);
    assert!(t.tx_hash.unwrap().starts_with("0x0696"));
    assert_eq!(sent, 1);
}

#[tokio::test]
async fn test_6_ready_rejection_beats_ready_wake() {
    let mut rec = history(QNTB1)
        .into_iter()
        .find(|(_, r)| r["status"] == 6)
        .unwrap()
        .1;
    rec["status"] = 3.into();
    let (out, sent) = run("t6", "0x0696", 1, true, rec).await;
    let Race::Polled(Err(e), _) = out else {
        panic!("готовый отказ сильнее пробуждения")
    };
    assert_eq!(e.code, ErrorCode::WithdrawRejected);
    assert_eq!(sent, 1);
}
