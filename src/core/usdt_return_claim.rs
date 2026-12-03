//! Файл: core/usdt_return_claim.rs
//! Что делает: занятость части возврата выручки, пока по ней идёт ручная команда («Перегнать» / «Перегнано вручную»,
//! manual_usdt.rs take): вторая кнопка той же части (сделка + площадка) получает отказ «Возврат этой части уже
//! разбирается» и не берёт устаревший снимок сделки. Занятость снимается, когда команда закончилась (Drop).
//! Перенесено без изменений из settlement_part_checkpoint.rs при удалении «Ручного управления» конверсии денежного
//! круга (решение 03.12.2026, шаг 4, часть 1): механизм работал и для BSC — поведение то же.
//! Кто вызывает: core/manual_usdt.rs (take).
//! От чего зависит: engine.rs (lk).
//! Настройки: нет.

use std::collections::HashSet;
use std::sync::{LazyLock, Mutex};

use super::engine::lk;
use super::types::VenueId;

/// Занятые части: «<сделка>@<площадка>».
static BUSY: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(Default::default);

/// Занятость части; снимается при выходе из команды.
pub(super) struct Claim(String);

impl Drop for Claim {
    fn drop(&mut self) {
        lk(&BUSY).remove(&self.0);
    }
}

/// Что делает: занять часть возврата. Принимает: id сделки, площадку части. Возвращает: занятость.
/// Ошибки: часть уже занята другой командой.
pub(super) fn claim(deal: &str, at: &VenueId) -> Result<Claim, String> {
    let key = format!("{deal}@{}", at.0);
    if lk(&BUSY).insert(key.clone()) {
        Ok(Claim(key))
    } else {
        Err("Возврат этой части уже разбирается".into())
    }
}
