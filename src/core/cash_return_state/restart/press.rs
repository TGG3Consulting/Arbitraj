//! Файл: core/cash_return_state/restart/press.rs
//! Что делает: решение 624 — «Перегнать» у части, чей прошлый вывод площадка приняла: до второго перевода бот ещё раз спрашивает о
//! прошлом:
//! - дошёл — часть закрыта, переводить нечего; закрыть не вышло (часть изменилась) — отказ, второго перевода всё равно нет;
//! - отклонён или откатился, либо о нём не узнать (ни ID, ни хеша не записано, а искать по номеру перевода площадка не умеет) —
//!   решает человек, как раньше (второе подтверждение, решение 611);
//! - всё остальное (ещё идёт, хеш есть, а прихода нет, нет связи, секреты заперты, ответ не разобран,
//!   подходит несколько выводов) — отказ с причиной, второй перевод не уходит.
//!
//! Граница: проверяется только вывод с записью «площадка приняла» (Deal.usdt_accepted). Ответ на сам запрос вывода потерян — записи
//! нет, спрашивать не по чему: действует решение 611 — «мог уйти», человек подтверждает дважды.
//!
//! Правки части — под одним замком учёта; сбой базы при закрытии части в памяти её не открывает (журнал — ledger_now.rs).
//! Кто вызывает: core/manual_cash.rs (command). От чего зависит: search.rs, restart.rs (lost), close.rs, told.rs. Настройки: нет.

use crate::core::cash_return_parts::{get, parse};
use crate::core::engine::{Core, lk};

use super::super::UsdtReturn;
use super::super::search::{Found, ask};
use super::told::Told;
use super::{close, lost};

/// Принимает: ядро, ключ части. Возвращает: Some(ответ человеку) — вывод дошёл, второй не нужен; None — прошлый не ушёл, узнать о нём
/// нечем или принятого вывода не было. Ошибки: текст — прошлый вывод не выяснен или дошёл, а запись не закрылась; второй не отправлен.
pub async fn past(core: &Core, key: &str) -> Result<Option<String>, String> {
    let (deal, at) = parse(key);
    let known = {
        let deals = lk(&core.inner.deals);
        deals.get(deal).and_then(|d| {
            let Some(UsdtReturn::NotReturned { amount, at, .. }) = get(d, at.as_ref()) else {
                return None;
            };
            let a = d.usdt_accepted.iter().find(|a| a.from == *at && a.part == *amount)?;
            Some(lost(core, d, a, &d.direction.buy_on))
        })
    };
    let Some(mut x) = known else {
        return Ok(None);
    };
    let got = Box::pin(ask(core, &mut x)).await;
    let why = match got {
        Ok(found @ Found::Credited(_)) => {
            let mut told = Told::default();
            close(core, &x, found, &mut told).await;
            let done = !told.back.is_empty();
            told.send(core).await;
            let text = format!("Сделка {deal}: прошлый возврат USDT дошёл (вывод {}) — второй перевод не нужен", x.relay);
            // Деньги дошли: второго перевода нет, даже если закрыть запись не вышло (close правит только нерешённую часть).
            return if done {
                Ok(Some(text))
            } else {
                Err(format!(
                    "Сделка {deal}: прошлый возврат дошёл (вывод {}), но запись не закрылась (часть за это время изменена) — \
                     второй перевод не отправлен",
                    x.relay
                ))
            };
        }
        Ok(Found::Back(_)) => return Ok(None),
        Err(w) if w.blind => return Ok(None),
        Ok(Found::Unknown(why)) => why,
        Err(w) => w.why,
    };
    Err(format!(
        "Сделка {deal}: прошлый вывод {} не выяснен ({why}) — второй перевод не отправлен. Бот продолжает искать; если деньги \
         дошли, нажмите «Перегнано вручную»",
        x.relay
    ))
}
