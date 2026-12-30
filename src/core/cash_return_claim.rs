//! Файл: core/cash_return_claim.rs
//! Что делает: занятость части возврата выручки, пока по ней идёт ручная команда («Перегнать» / «Перегнано вручную»,
//! manual_cash.rs take): вторая кнопка той же части (сделка + площадка) получает отказ «Возврат этой части уже
//! разбирается» и не берёт устаревший снимок сделки. Занятость снимается, когда команда закончилась (Drop).
//! Перенесено без изменений из settlement_part_checkpoint.rs при удалении «Ручного управления» конверсии денежного
//! круга (решение 03.12.2026, шаг 4, часть 1): механизм работал и для BSC — поведение то же.
//! Кто вызывает: core/manual_cash.rs (take).
//! От чего зависит: engine.rs (lk).
//! Настройки: нет.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use super::cash_return_parts::Spot;
use super::engine::lk;

/// Занятые части: «<сделка>@<площадка>», у второй и дальше на той же площадке — ещё «#<номер>» (решение 770).
static BUSY: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// Занятость части; снимается при выходе из команды.
pub(super) struct Claim(String);

impl Drop for Claim {
    fn drop(&mut self) {
        lk(&BUSY).remove(&self.0);
    }
}

/// Что делает: занять часть возврата. Принимает: id сделки, место части. Возвращает: занятость.
/// Ошибки: часть уже занята другой командой.
pub(super) fn claim(deal: &str, spot: &Spot) -> Result<Claim, String> {
    let no = spot.no.map(|n| format!("#{n}")).unwrap_or_default();
    let key = format!("{deal}@{}{no}", spot.at.0);
    if lk(&BUSY).insert(key.clone()) {
        Ok(Claim(key))
    } else {
        Err("Возврат этой части уже разбирается".into())
    }
}
