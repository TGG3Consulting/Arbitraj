//! Файл: core/manual_own/claim.rs
//! Что делает: решение 587 (п. 2) — единый хозяин записи при «Продано вручную» и «Вернуть боту». Право закрыть сделку — у
//! того, кто держит монету (coin_ride::take) И этим же нажатием снял запись под замком. Раньше смотрели только шаг: пока
//! «Продать сейчас» или «Беру на себя» ждали сеть (алерт уже снят, шаг в учёте ещё «ждёт человека»), ввод закрывал сделку,
//! а их копия потом затирала закрытие — выручка бота могла уехать второй раз.
//! Порядок замков — deals → alerts → holdings (как manual_price_exec.rs claim), под замками ожиданий нет.
//! Кто вызывает: manual_halted.rs (sold_manually), manual_return.rs (return_to_bot), credit_rest_park.rs (take_empty).
//! От чего зависит: deal.rs, credit_fact.rs (остаток «не присвоено»), engine.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};
use crate::core::types::{ManualHolding, VenueId};
use crate::notify::human as hu;

/// Сколько монет у человека: количество сделки и остаток «не присвоено» (решение 413). Ошибок нет.
pub fn coins(d: &Deal) -> Decimal {
    d.qty + crate::core::credit_fact::rest(d).unwrap_or_default()
}

/// Есть ли у сделки запись, по которой её закрывает человек: Halted — сам шаг; «ждёт решения» — её алерт; «Беру на себя» —
/// её запись. Принимает: сделку, есть ли алерт, есть ли запись «Беру на себя». Ошибки: текст отказа.
fn owned(d: &Deal, alert: bool, holding: bool) -> Result<(), String> {
    match d.step {
        Step::Halted => Ok(()),
        Step::WaitingHuman if alert => Ok(()),
        Step::TakenOver if holding => Ok(()),
        Step::WaitingHuman | Step::TakenOver => Err(format!(
            "сделку {} уже ведёт другая кнопка, или её монеты возвращены боту — обновите экран",
            d.id
        )),
        step => Err(format!(
            "сделку {} ведёт бот или она закрыта (шаг {step:?})",
            d.id
        )),
    }
}

/// Быстрая проверка без изменений: сделка есть, её запись на месте, баланс не проверяется. Принимает: ядро, id сделки.
/// Возвращает: копию сделки. Ошибки: сделки нет, запись не её, идёт проверка баланса.
pub fn look(core: &Core, id: &str) -> Result<Deal, String> {
    let deals = lk(&core.inner.deals);
    let d = deals.get(id).ok_or(format!("сделки {id} нет"))?;
    let alerts = lk(&core.inner.alerts);
    if alerts.values().any(|(a, _)| a.deal_id == id && a.balance_recovery.is_some()) {
        return Err("Сначала подтвердите баланс кнопкой проверки".into());
    }
    let alert = alerts.values().any(|(a, _)| a.deal_id == id);
    let holding = lk(&core.inner.holdings).values().any(|(h, _)| h.deal_id == id);
    owned(d, alert, holding)?;
    Ok(d.clone())
}

/// Кто захватывает сделку.
pub enum Asked<'a> {
    /// Человек ввёл сумму: площадка из его команды.
    Question(Option<&'a VenueId>),
    /// Бот уточняет свою прежнюю продажу (late_ask.rs): суммы человека в этом захвате нет, сверять нечего.
    OwnSale,
}

/// Площадка вопроса «Продано вручную» — та же, куда сейчас запишутся деньги (решение 621: отказ вывода мог прийти, пока человек
/// вводил сумму). Замок записей перевода берётся после замка сделок. Ошибки: другая или не названа (вкладка открыта до
/// обновления бота) — текст отказа.
pub fn same_place(d: &Deal, asked: Option<&VenueId>) -> Result<(), String> {
    let now = super::stop_book::place_of(d).unwrap_or_else(|| d.at.clone());
    match asked {
        Some(v) if *v == now => Ok(()),
        Some(v) => Err(format!(
            "площадка сделки {} сменилась: вопрос был о {}, теперь {} — сумма не записана, нажмите «Продано вручную» ещё раз",
            d.id,
            hu::venue(&v.0),
            hu::venue(&now.0)
        )),
        None => Err(format!(
            "сумма по сделке {} не записана: команда не назвала площадку — обновите экран и нажмите «Продано вручную» ещё раз, сейчас площадка {}",
            d.id,
            hu::venue(&now.0)
        )),
    }
}

/// Захват: под замками снова та же проверка, количество — то же, о котором был ввод; записи сделки сняты, шаг Selling
/// (повторное нажатие получит отказ). Вызывать, держа монету. Принимает: ядро, id сделки, количество из проверки ввода,
/// кто захватывает. Возвращает: копию сделки. Ошибки: как look; количество или площадка
/// изменились. При отказе ничего не изменено.
pub fn take(core: &Core, id: &str, coins_seen: Decimal, asked: Asked<'_>) -> Result<Deal, String> {
    let mut deals = lk(&core.inner.deals);
    let d = deals.get_mut(id).ok_or(format!("сделки {id} нет"))?;
    let mut alerts = lk(&core.inner.alerts);
    let mut holdings = lk(&core.inner.holdings);
    if alerts.values().any(|(a, _)| a.deal_id == id && a.balance_recovery.is_some()) {
        return Err("Сначала подтвердите баланс кнопкой проверки".into());
    }
    let alert = alerts.values().any(|(a, _)| a.deal_id == id);
    let holding = holdings.values().any(|(h, _)| h.deal_id == id);
    owned(d, alert, holding)?;
    if coins(d) != coins_seen {
        return Err(format!(
            "количество монет сделки {id} изменилось ({coins_seen} → {}) — введите сумму снова",
            coins(d)
        ));
    }
    if let Asked::Question(at) = asked {
        same_place(d, at)?;
    }
    alerts.retain(|_, (a, _)| a.deal_id != id);
    holdings.retain(|_, (h, _)| h.deal_id != id);
    d.step = Step::Selling;
    Ok(d.clone())
}

/// Решение 618 (К5): захват ПУСТОЙ остановленной сделки кругом сверки (credit_rest_park.rs close_empty) — под одним замком
/// проверка «остановлена, монет и остатка нет» и шаг Selling: «Продано вручную» после этого получит отказ, а если человек
/// успел раньше — его запись не трогается. Монету не занимает: монет у сделки нет. Принимает: ядро, id сделки.
/// Возвращает: копию сделки; None — сделки нет, взята человеком или монеты есть. Ошибок нет.
pub fn take_empty(core: &Core, id: &str) -> Option<Deal> {
    let mut deals = lk(&core.inner.deals);
    let d = deals.get_mut(id)?;
    if d.step != Step::Halted || coins(d) > Decimal::ZERO {
        return None;
    }
    d.step = Step::Selling;
    Some(d.clone())
}

/// «Вернуть боту»: снять запись «Беру на себя» под замком. Вызывать, держа монету. Принимает: ядро, id записи. Возвращает:
/// запись и её сделку. Ошибки: записи нет — её уже закрыли («Продано вручную») или вернули.
pub fn take_holding(core: &Core, id: &str) -> Result<(ManualHolding, Deal), String> {
    let found = lk(&core.inner.holdings).remove(id);
    found.ok_or_else(|| format!("записи {id} уже нет — сделку закрыла другая кнопка"))
}

/// «Вернуть боту» не удалась — запись возвращается на экран. Принимает: ядро, запись и её сделку. Ошибок нет.
pub fn give_back(core: &Core, h: ManualHolding, d: Deal) {
    lk(&core.inner.holdings).insert(h.id.clone(), (h, d));
}
