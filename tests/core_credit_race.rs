//! Файл: tests/core_credit_race.rs
//! Что делает: решение 516 — гонка «ответ отправителя ↔ доказанный приход» (core/transfer_race.rs) на выгрузке сервера
//! 11.12.2026 (tests/data/credit_race_2026-12-11/): сделки QNTB‑1 (20261211143055128QNTB) и QNTB‑2
//! (20261211143058895QNTB), binance → bsc_dex, общая очередь истории выводов Binance 6 с.
//! - тесты 1, 2: запрос статуса стоит в очереди Binance, приходит поступление из записанной квитанции → Chain сразу,
//!   неначатый запрос удалён (к площадке не ушёл); по записи ответ Binance пришёл на 15 911 / 5 248 мс позже события;
//! - тест 3 (решение 418): два ожидания той же суммы → досрочного зачисления нет, ждём записанный ответ (Sent, хеш);
//! - тест 4: снимок единиц при выводе не равен текущим → досрочного зачисления нет;
//! - тест 5: адресное зачисление, квитанция не подтверждает приход → нет; проверок квитанции = пробуждений; пара —
//!   квитанция QNTB‑1 подтверждает → зачисление.
//!
//! Тест 6 (готовый отказ сильнее пробуждения) ждёт записи реального отказа вывода — TASKS.md (решение 516).
//! Кто вызывает: cargo test. От чего зависит: tests/credit_race_common, arb::core (transfer_race, credit_event).

mod credit_race_common;

use arb::core::transfer_race::Race;
use arb::core::types::TransferStatus;
use credit_race_common::*;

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
        let (out, sent, _) = run(Case::new(order, prefix, with_hash.1.clone())).await;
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
    let c = Case {
        tickets: 2,
        release: true,
        ..Case::new("t3", "0x0696", sent_qntb1())
    };
    let (out, sent, _) = run(c).await;
    let Race::Polled(Ok(t), _) = out else {
        panic!("решение 418: только ответ отправителя")
    };
    assert_eq!(t.status, TransferStatus::Sent);
    assert!(t.tx_hash.unwrap().starts_with("0x0696"));
    assert_eq!(sent, 1);
}
