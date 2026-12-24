//! Файл: core/settlement_unit_pick.rs
//! Что делает: порядок единицы тикера биржи «объявление API → число владельца» (решение 561; вынесено из
//! settlement_unit.rs решением 622 без изменений).
//! Кто вызывает: core/settlement_unit.rs (leg, ratio).
//! От чего зависит: core/types. Настройки: нет (venue.ticker_units читает вызывающий).

use rust_decimal::Decimal;

use crate::core::types::VenueId;

/// Решение 561: порядок единицы тикера биржи — объявление API → число владельца (venue.ticker_units) → None (дальше 1).
/// Принимает: площадку, сторону вывода, объявление адаптера, число владельца (per_raw). Возвращает: единицу или None.
/// Ошибки: число владельца расходится с объявлением API; вывод монеты при числе владельца ≠ 1 (вывод закрыт, пока
/// единица суммы вывода не подтверждена фактом — Р20(4)). Тексты без меняющихся чисел.
pub(in crate::core) fn pick(
    v: &VenueId,
    withdrawal: bool,
    declared: Option<Decimal>,
    owner: Option<Decimal>,
) -> Result<Option<Decimal>, String> {
    match (declared, owner) {
        (Some(u), Some(n)) if u != n => Err(format!(
            "{}: единица тикера в venue.ticker_units не совпадает с объявленной API — сделки нет",
            v.0
        )),
        (Some(u), _) => Ok(Some(u)),
        (None, Some(n)) if withdrawal && n != Decimal::ONE => Err(format!(
            "{}: вывод монеты закрыт — единица тикера задана владельцем (venue.ticker_units, решение 561)",
            v.0
        )),
        (None, n) => Ok(n),
    }
}
