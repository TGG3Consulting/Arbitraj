//! Файл: core/precheck_settle_sell_tests.rs
//! Что проверяет: дополнение к аудиту ядра Base (28.11.2026) — разбор ответа симуляции продажи DEX у денежного круга
//! такой же, как у обычной сделки BSC (precheck_dex_sell.rs, решение 380): «пополнить нечем» (Short) с проверяемым
//! объёмом — пересчёт, а не отказ; без проверяемого объёма — отказ; NotApplicable — журнал и сделка по котировке, а не
//! отказ; прочая ошибка — отказ с кодом. Текст Short — из записанного отказа живого бота 17.11 (решение 380, шапка
//! precheck_dex_sell.rs: «у кошелька 0 единиц входа … пула-источника … нет»).
//! Кто вызывает: cargo test.
//! От чего зависит: precheck_settle_sell.rs (next, cuttable), gateway/errors.rs, core/types (presell).

use rust_decimal::Decimal;

use super::{Next, cuttable, next};
use crate::core::types::{PresellOutcome, PresellShort};
use crate::gateway::errors::{ErrorCode, GatewayError};

const SHORT_WHY: &str = "у кошелька 0 единиц входа, пула-источника нет";

fn short(fundable: i64) -> PresellShort {
    PresellShort {
        need: Decimal::from(100),
        fundable: Decimal::from(fundable),
        why: SHORT_WHY.into(),
        no_credit: None,
        credit_why: String::new(),
    }
}

#[test]
fn short_with_fundable_volume_is_cut_not_rejected() {
    let s = match next(Ok(PresellOutcome::Short(short(40))), "base_dex") {
        Next::Short(s) => s,
        other => panic!("ожидался пересчёт, получено {other:?}"),
    };
    assert!(cuttable(&s));
    assert_eq!(s.fundable, Decimal::from(40));
}

#[test]
fn short_without_fundable_volume_is_rejected() {
    let Next::Short(s) = next(Ok(PresellOutcome::Short(short(0))), "base_dex") else {
        panic!("ожидался Short")
    };
    assert!(!cuttable(&s));
}

#[test]
fn not_applicable_goes_by_quote_like_bsc() {
    let e = GatewayError::new(
        ErrorCode::NotApplicable,
        None,
        "у площадки нет симуляции продажи до покупки",
    );
    assert_eq!(
        next(Err(e), "base_dex"),
        Next::Skip("у площадки нет симуляции продажи до покупки".into())
    );
}

#[test]
fn other_error_is_rejected_with_code() {
    let e = GatewayError::new(ErrorCode::NoRoute, None, "маршрута нет");
    let Next::Fail(t) = next(Err(e), "base_dex") else {
        panic!("ожидался отказ")
    };
    assert!(
        t.starts_with("продажа на base_dex не пройдёт: маршрута нет"),
        "{t}"
    );
    assert!(t.contains("NoRoute"), "{t}");
}
