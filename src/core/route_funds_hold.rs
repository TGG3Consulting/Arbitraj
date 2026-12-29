//! Файл: core/route_funds_hold.rs
//! Что делает: решение 528 — постановка паузы направления до пополнения биржи покупки (route_funds.rs) после отказа
//! покупки «не хватает средств»: только у биржи с venue.balance_events = да (иначе снять паузу событием нечем).
//! Решение 770: у биржи со списком валют паузу ставит и «свободно 0» предпроверки (on_zero), а ждущее направление не доходит до замка монеты
//! (waits). Списка нет — ни того, ни другого.
//! Кто вызывает: core/executor.rs (отказ покупки без паузы решения 266; отказ предпроверки; вход кандидата).
//! От чего зависит: route_funds.rs, limits.rs (текст «свободно 0»), settings.
//! Настройки: venue.balance_events (существующая).

use crate::core::types::Direction;
use crate::settings::read::At;
use crate::settings::venue_quotes;

use super::engine::Core;

/// У биржи покупки задан список валют. Первое сравнение — в памяти: у бота без списков дальше него не идёт. Ошибок нет.
fn listed(core: &Core, d: &Direction) -> bool {
    core.inner.cash_rates.any() && venue_quotes::is_set(&core.inner.deps.settings, &d.buy_on.0)
}

/// Решение 770: ждёт ли направление пополнения — до замка монеты. Возвращает: причину отказа; None — не ждёт или списка валют у биржи нет.
/// Ошибок нет.
pub fn waits(core: &Core, d: &Direction) -> Option<String> {
    if !listed(core, d) {
        return None;
    }
    let (v, since) = super::route_funds::waiting(d)?;
    Some(format!("ждёт пополнения {} с {since}", v.0))
}

/// Решение 770: предпроверка отказала «свободно 0» — пауза, как после отказа ордера. Свободное занял резерв возвратов — паузы нет: снять её
/// уменьшением резерва пока нечем (П6.2). Принимает: ядро, направление, счётчик до предпроверки, её отказ. Ошибок нет.
pub fn on_zero(core: &Core, d: &Direction, epoch: u64, why: &str) -> Option<String> {
    if !listed(core, d) {
        return None;
    }
    let at = At { venue: Some(&d.buy_on.0), coin: None };
    let cur = venue_quotes::name(&core.inner.deps.settings, at, &d.buy_cash).ok()?;
    (why == super::limits::none_free(&d.buy_on, &cur)).then(|| hold(core, d, epoch))?
}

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
