//! Файл: core/deal_closed_group.rs
//! Что делает: решение 672 — чьё deal.closed ждёт общего возврата группы докупки (решения 236, 394). Затраты возврата ложатся на одну
//! сделку, носителя: первую сделку группы, если её выручка в пуле, иначе первую закрывшуюся в нём (bearer). Ждала только первая, и у
//! вложенной-носителя сообщение уходило с фактом без затрат, а через минуты итог менялся.
//! - Сделка группы, чья выручка ждёт общего возврата, закрывается с отложенным сообщением (deal_closed.rs hold); кто носитель, видно под
//!   замком групп, когда её часть вошла в пул (push).
//! - Не носитель — сообщение уходит сразу (tell). Была носителем и уступила первой сделке группы — тоже сразу.
//! - Носитель ждёт конца возврата: сообщение шлёт cash_return_state.rs, как у одиночной сделки; сорванный возврат — тоже конец.
//!
//! Причина остаётся в сделке до отправки: обрыв — после запуска сообщение уйдёт (ledger_load.rs).
//! Деньги, пул и выбор носителя здесь не меняются.
//! Кто вызывает: coin_group.rs (after_close), coin_group_flush.rs (bearer). От чего зависит: coin_group.rs (Part), deal_closed.rs,
//! engine.rs. Настройки: нет.

use super::coin_group::Part;
use super::deal::Step;
use super::engine::{Core, lk};

/// Носитель общего возврата частей `parts` группы `g`: на него лягут затраты. None — частей нет. Ошибок нет.
pub(super) fn bearer<'a>(g: &str, parts: &'a [Part]) -> Option<&'a Part> {
    parts.iter().find(|p| p.deal == g).or(parts.first())
}

/// Часть закрывшейся сделки — в пул (под замком групп). Возвращает: чьё сообщение больше не ждёт. Ошибок нет.
pub(super) fn push(g: &str, parts: &mut Vec<Part>, part: Part) -> Vec<String> {
    let way = part.way.clone();
    // Решение 770: носитель — среди частей того же пути: другие уйдут своим возвратом.
    let id = |parts: &[Part]| {
        let same: Vec<Part> = parts.iter().filter(|p| p.way == way).cloned().collect();
        bearer(g, &same).map(|p| p.deal.clone())
    };
    let mut free: Vec<String> = id(&parts[..]).into_iter().chain([part.deal.clone()]).collect();
    parts.push(part);
    let now = id(&parts[..]);
    free.retain(|x| Some(x) != now.as_ref());
    free
}

/// Отложенные deal.closed этих сделок — в очередь уведомлений. Принимает: ядро, итог push. Ошибок нет.
pub(super) fn tell(core: &Core, free: &[String]) {
    for id in free {
        let d = lk(&core.inner.deals).get(id).filter(|d| d.step == Step::Closed).cloned();
        if let Some((d, why)) = d.and_then(|d| d.closed_notice.clone().map(|why| (d, why))) {
            super::deal_closed::post(core, &d, &why, true);
        }
    }
}
