//! Файл: core/cash_return_state/restart/press.rs
//! Что делает: решение 624 — «Перегнать» у части, чей прошлый вывод площадка приняла, а дошёл ли он, не доказано: до второго
//! перевода бот ещё раз спрашивает о прошлом. Дошёл — часть закрыта, переводить нечего. Ответа нет — решает человек, как раньше
//! (второе подтверждение — решение 611). Чужая правка части за это время — ничего не делаем: правки под одним замком учёта.
//! Кто вызывает: core/manual_cash.rs (command). От чего зависит: search.rs, restart.rs (close), told.rs. Настройки: нет.

use crate::core::cash_return_parts::{get, parse};
use crate::core::engine::{Core, lk};

use super::super::UsdtReturn;
use super::super::search::{Found, ask};
use super::told::Told;
use super::{close, lost};

/// Принимает: ядро, ключ части. Возвращает: ответ человеку — вывод дошёл, второй перевод не нужен; None — не доказано или
/// спрашивать не о чем. Ошибок нет.
pub async fn arrived(core: &Core, key: &str) -> Option<String> {
    let (deal, at) = parse(key);
    let mut x = {
        let deals = lk(&core.inner.deals);
        let d = deals.get(deal)?;
        let Some(UsdtReturn::NotReturned { amount, at, .. }) = get(d, at.as_ref()) else {
            return None;
        };
        let a = d.usdt_accepted.iter().find(|a| a.from == *at && a.part == *amount)?;
        lost(core, d, a, &d.direction.buy_on)
    };
    let Ok(found @ Found::Credited(_)) = Box::pin(ask(core, &mut x)).await else {
        return None;
    };
    let mut told = Told::default();
    close(core, &x, found, &mut told).await;
    let done = !told.back.is_empty();
    told.send(core).await;
    done.then(|| format!("Сделка {deal}: прошлый возврат USDT дошёл (вывод {}) — второй перевод не нужен", x.relay))
}
