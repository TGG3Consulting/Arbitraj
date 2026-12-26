//! Файл: notify/press_event_take.rs
//! Что делает: решение 670 — кнопка тревоги «Беру на себя» у идущей закрытой продажи (ct.<ID сделки>): вопрос с монетой и количеством
//! сейчас, затем «Да» — команда ядра ClosedTake (core/closed_take.rs), та же, что у интерфейса. Срока у кнопки нет: бот по ней ничего не
//! продаёт, а не идёт ли продажа — проверяет ядро.
//! Решение 685: ею же — «Решу сам» у сделки, которая ждёт открытия вывода (acts_e.rs stop_wait).
//! Кто вызывает: notify/press_event.rs. От чего зависит: press.rs (Ctx), press_event.rs (pending), core/engine.rs. Настроек нет.

use crate::core::types::ManualAction;

use super::mirror_state::Pending;
use super::press::Ctx;
use super::press_event::pending;

/// Вопрос «забрать монету?». Ошибки: текст для нажавшего — сделки уже нет или она закрыта.
pub(super) fn ev_take(c: &Ctx<'_>, id: &str) -> Result<Pending, String> {
    let d = c.core.deals().into_iter().find(|d| d.id == id && d.is_open());
    let d = d.ok_or_else(|| format!("Сделка {id} уже закрыта"))?;
    // Решение 685: сделка ждёт открытия вывода — команда та же, вопрос другой: монета остаётся в сделке.
    if crate::core::withdraw_closed::waiting(&d) {
        let q = format!(
            "Не ждать открытия вывода и решить самому: {} {} на {} (сделка {id})? Бот поставит запись с кнопками «Продать сейчас» и другими.",
            d.qty,
            d.held_asset().ticker,
            super::human::venue(&d.at.0)
        );
        return Ok(pending(ManualAction::ClosedTake { deal_id: id.into() }, None, q));
    }
    if crate::core::withdraw_closed::over(c.core, &d) {
        return Err(format!("Сделка {id} открытия вывода уже не ждёт — что с ней сейчас, смотрите на экране «Сделки»"));
    }
    let q = format!(
        "Забрать {} {} на {} (сделка {id})? Попытка, которая уже у строителей, доиграет: вошла — монета продана, не вошла — она ваша, и бот \
         её больше не продаёт.",
        d.qty,
        d.held_asset().ticker,
        super::human::venue(&d.at.0)
    );
    Ok(pending(ManualAction::ClosedTake { deal_id: id.into() }, None, q))
}
