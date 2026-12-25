//! Файл: core/return_prep_tests.rs
//! Что делает: решение 681 — состояния попыток вывода (return_prep.rs): не ушёл, исход неизвестен, не попал в блок без отмены;
//! когда признак «возврат готовится» возвращается, а когда нет. Проверка механизма: ошибки составлены тестом.
//! Кто вызывает: cargo test. От чего зависит: core/return_prep.rs.

use super::*;
use crate::core::types::{ChainTx, SendMethod, TxOutcome};
use alloy_primitives::B256;

fn v() -> VenueId {
    VenueId("mexc".into())
}

fn err(code: ErrorCode) -> GatewayError {
    GatewayError::new(code, Some(v()), format!("{code:?}"))
}

/// Перевод ушёл в сеть, в блок не попал; отмена — если задана.
fn out_of_block(cancel: Option<B256>) -> GatewayError {
    err(ErrorCode::TxNotIncluded).with_tx(ChainTx {
        hash: B256::repeat_byte(3),
        nonce: 1,
        channels: vec![],
        method: SendMethod::Single,
        outcome: TxOutcome::NotIncluded,
        block: None,
        gas_used: None,
        gas_bnb: None,
        tip_bnb: None,
        cancel_hash: cancel,
        cancel_gas_bnb: None,
        approve_gas_bnb: None,
        tip_hash: None,
        tip_gas_bnb: None,
    })
}

/// Одна попытка кончилась ошибкой, начался следующий круг. Возвращает: (признак стоит, «не отправляли», исход неизвестен).
fn after(deal: &str, e: GatewayError) -> (bool, bool, bool) {
    let mut t = Tries::default();
    t.prepare(deal, &v());
    t.next();
    assert!(waiting(deal, &v()) && t.not_sent());
    t.ask();
    assert!(!waiting(deal, &v()) && !t.not_sent());
    t.failed(&e);
    assert!(!waiting(deal, &v()) && !t.not_sent(), "сам отказ — ещё не «не отправляли»");
    t.next();
    (waiting(deal, &v()), t.not_sent(), t.unknown("срыв").is_some())
}

#[test]
fn three_outcomes_of_an_attempt() {
    let (unsent, doubt, loose) = ((true, true, false), (false, false, true), (false, false, false));
    let mut early = err(ErrorCode::Unreachable);
    early.unsent = true;
    assert_eq!(after("p1", err(ErrorCode::WithdrawLocked)), unsent);
    assert_eq!(after("p2", err(ErrorCode::QueueHalted)), unsent);
    assert_eq!(after("p3", early), unsent);
    assert_eq!(after("p4", out_of_block(Some(B256::repeat_byte(4)))), unsent);
    assert_eq!(after("p5", err(ErrorCode::Unreachable)), doubt);
    assert_eq!(after("p6", err(ErrorCode::BadResponse)), doubt);
    assert_eq!(after("p7", err(ErrorCode::OutcomeUnknown)), doubt);
    assert_eq!(after("p8", out_of_block(None)), loose);
    assert!(!waiting("p1", &v()), "перевод кончился — признака нет");
}

/// Сомнение не проходит: позднее доказанное «не ушёл» его не снимает; ищем по попытке, у которой есть след.
#[test]
fn doubt_stays_and_prefers_the_attempt_with_a_trace() {
    let mut t = Tries::default();
    t.prepare("p9", &v());
    let mut traced = out_of_block(None);
    traced.code = ErrorCode::OutcomeUnknown;
    for e in [err(ErrorCode::Unreachable), traced, err(ErrorCode::BadResponse), err(ErrorCode::WithdrawLocked)] {
        t.next();
        t.ask();
        t.failed(&e);
    }
    t.next();
    assert!(!t.not_sent() && !waiting("p9", &v()));
    let e = t.unknown("счёт занят").unwrap();
    assert_eq!(e.code, ErrorCode::OutcomeUnknown);
    assert!(e.tx.is_some() && !e.unsent);
    assert!(e.message.contains("счёт занят") && e.message.contains("вывод не повторяем"));
}

/// Обычный перевод: признака нет ни на одном шаге.
#[test]
fn ordinary_transfer_has_no_flag() {
    let mut t = Tries::default();
    t.next();
    assert!(!waiting("p10", &v()) && t.not_sent());
    t.ask();
    assert!(!waiting("p10", &v()) && !t.not_sent());
}

/// Прежний возврат сделки кончился позже, чем начался новый: чужую запись он не снимает.
#[test]
fn old_attempt_does_not_drop_the_new_flag() {
    let (mut old, mut new) = (Tries::default(), Tries::default());
    old.prepare("p11", &v());
    new.prepare("p11", &v());
    drop(old);
    assert!(waiting("p11", &v()));
    drop(new);
    assert!(!waiting("p11", &v()));
}
