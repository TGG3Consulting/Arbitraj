//! Файл: tests/core_credit_race_units.rs
//! Что делает: решение 516, тесты 4 и 5 проекта на выгрузке 11.12.2026 (tests/data/credit_race_2026-12-11/), сделка
//! QNTB‑1, binance → bsc_dex:
//! - тест 4: снимок единиц при выводе (1:1) не равен текущим (единицы направления не подтверждены — реестр пуст) →
//!   досрочного зачисления нет, ждём ответ отправителя;
//! - тест 5: адресное зачисление (indexed), событие с хешем записанной квитанции 0xd6eb… (перевод на другой адрес) —
//!   квитанция не подтверждает приход на адрес вывода → зачисления нет, квитанция проверена на каждом пробуждении;
//!   пара — квитанция QNTB‑1 (Transfer на адрес вывода) → зачисление, одна проверка, запрос не ушёл.
//!
//! Квитанцию по хешу отдаёт Replay (tests/credit_race_common/replay_venue.rs) из записанных квитанций узла.
//! Кто вызывает: cargo test. От чего зависит: tests/credit_race_common.

mod credit_race_common;

use arb::core::settlement_unit::UnitRatio;
use arb::core::transfer_race::Race;
use credit_race_common::*;

#[tokio::test]
async fn test_4_units_changed_since_withdrawal_no_chain() {
    // Снимок единиц при выводе — 1:1, сейчас единицы направления не подтверждены (реестр пуст) — не совпали.
    let c = Case {
        release: true,
        units: Some(UnitRatio::IDENTITY),
        ..Case::new("t4", "0x0696", sent_qntb1())
    };
    let (out, sent, checks) = run(c).await;
    assert!(
        matches!(out, Race::Polled(Ok(_), _)),
        "единицы не совпали — только ответ отправителя"
    );
    assert_eq!((sent, checks), (1, 0));
}

#[tokio::test]
async fn test_5_indexed_receipt_not_credited_no_chain() {
    // Событие с хешем записанной квитанции 0xd6eb… (11.12, перевод на другой адрес) — квитанция не подтверждает приход
    // на кошелёк вывода QNTB‑1: зачисления нет; проверка квитанции — на каждом пробуждении (событие + 2).
    let c = Case {
        event: "0xd6eb",
        release: true,
        indexed: true,
        wakes: 2,
        ..Case::new("t5", "0x0696", sent_qntb1())
    };
    let (out, sent, checks) = run(c).await;
    assert!(
        matches!(out, Race::Polled(Ok(_), _)),
        "квитанция не «зачислено» — только ответ отправителя"
    );
    assert_eq!(sent, 1);
    assert_eq!(checks, 3, "проверок квитанции = пробуждений");
}

#[tokio::test]
async fn test_5_indexed_receipt_credited_is_chain() {
    // Пара к тесту 5: квитанция QNTB‑1 (Transfer на адрес вывода) — зачисление по приходу, одна проверка.
    let c = Case {
        indexed: true,
        ..Case::new("t5ok", "0x0696", sent_qntb1())
    };
    let (out, sent, checks) = run(c).await;
    assert!(matches!(out, Race::Chain(_, None)));
    assert_eq!((sent, checks), (0, 1));
}
