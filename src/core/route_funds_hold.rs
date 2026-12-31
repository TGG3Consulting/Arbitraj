//! Файл: core/route_funds_hold.rs
//! Что делает: решение 528 — постановка паузы направления до пополнения биржи покупки (route_funds.rs) после отказа
//! покупки «не хватает средств»: только у биржи с venue.balance_events = да (иначе снять паузу событием нечем).
//! Решение 770: у биржи со списком валют паузу ставит и «свободно 0» предпроверки (on_zero — по прочитанному остатку, free_cash.rs), а ждущее направление не доходит до замка монеты
//! (waits). Списка нет — ни того, ни другого.
//! Кто вызывает: core/executor.rs (отказ покупки без паузы решения 266; отказ предпроверки; вход кандидата).
//! От чего зависит: route_funds.rs, free_cash.rs (остаток, прочитанный предпроверкой), settings.
//! Настройки: venue.balance_events (существующая).

use crate::core::types::Direction;
use crate::settings::read::At;

use super::engine::Core;

/// Решение 770: ждёт ли направление пополнения — до замка монеты. Возвращает: причину отказа; None — не ждёт или списка валют у биржи нет.
/// Ошибок нет.
pub fn waits(core: &Core, d: &Direction) -> Option<String> {
    if !super::free_cash::listed(core, &d.buy_on) {
        return None;
    }
    let (v, since) = super::route_funds::waiting(d)?;
    Some(format!("ждёт пополнения {} с {since}", v.0))
}

/// Решение 770: предпроверка прочитала «свободно 0» — пауза, как после отказа ордера. Свободное занял резерв возвратов — паузы нет: снять её
/// уменьшением резерва пока нечем (П6.2). Принимает: ядро, направление, до предпроверки — счётчик пополнений и число чтений остатка
/// (free_cash::reads). Ошибок нет.
pub fn on_zero(core: &Core, d: &Direction, (epoch, reads): (u64, u64)) -> Option<String> {
    super::free_cash::zero(core, d, reads).then(|| pause(core, d, epoch))?
}

/// Биржа отказала покупке «не хватает средств»: решение 770 — денег в этой валюте нет, пока остаток не вырастет; пауза — pause. Ошибок нет.
pub fn hold(core: &Core, d: &Direction, epoch: u64) -> Option<String> {
    super::free_cash::refused(core, d);
    pause(core, d, epoch)
}

/// Поставить паузу. Принимает: ядро, направление, счётчик пополнений до ордера. Возвращает: пометку для записи
/// закрытия; None — не поставлена (события баланса выключены / не заданы, пополнение уже пришло). Ошибок нет.
fn pause(core: &Core, d: &Direction, epoch: u64) -> Option<String> {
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
