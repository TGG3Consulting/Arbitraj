//! Файл: core/route_funds_hold.rs
//! Что делает: решение 528 — постановка паузы направления до пополнения биржи покупки (route_funds.rs) после отказа
//! покупки «не хватает средств»: только у биржи с venue.balance_events = да (иначе снять паузу событием нечем).
//! Кто вызывает: core/executor.rs (отказ покупки без паузы решения 266).
//! От чего зависит: route_funds.rs, settings.
//! Настройки: venue.balance_events (существующая).

use crate::core::types::Direction;
use crate::settings::read::At;

use super::engine::Core;

/// Поставить паузу. Принимает: ядро, направление, счётчик пополнений до ордера. Возвращает: пометку для записи
/// закрытия; None — не поставлена (события баланса выключены / не заданы, пополнение уже пришло). Ошибок нет.
pub fn hold(core: &Core, d: &Direction, epoch: u64) -> Option<String> {
    let at = At {
        venue: Some(&d.buy_on.0),
        coin: None,
    };
    let on = core
        .inner
        .deps
        .settings
        .flag("venue.balance_events", at)
        .ok()?;
    if !on || !super::route_funds::hold(d, epoch, chrono::Utc::now()) {
        return None;
    }
    Some(format!(
        "; направление ждёт пополнения {} (снимется поступлением котируемой монеты, закрытием сделки, «Старт» или \
         кнопкой «Снять паузу», решение 528)",
        d.buy_on.0
    ))
}
