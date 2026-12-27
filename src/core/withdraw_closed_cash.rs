//! Файл: core/withdraw_closed_cash.rs
//! Что делает: решение 731 — деньги без сделки в пути и закрытый биржей вывод (частота запросов, решения 684, 685). Возврат USDT ждёт конца
//! закрытия и попыток usdt.return_retries_max на него не тратит; «отдельно» с такой биржи сейчас не берёт, «Купить газ» на ней не начинает.
//! - opened — ждёт, пока вывод открыт. Место — в той же очереди, что у ждущих сделок (withdraw_closed_seat.rs): просыпаются по одной с
//!   шагом адаптера, а не залпом, от которого биржа закрыла бы вывод снова. Закрыла снова — ждёт снова: деньги уйти не могли;
//! - refusal — причина словами, если вывод закрыт сейчас.
//!
//! Срок не известен (биржа его не называет) — ожидания нет, поведение прежнее. Площадка не биржа — то же.
//! Кто вызывает: cash_return_job.rs (первая попытка), cash_return_retry.rs (повтор — до захвата), cash_return_attempt.rs («Перегнать»),
//! cash_return_pieces.rs (каждый кусок), cash_return.rs (separate), gas_buy_plan.rs (план). От чего зависит: withdraw_closed.rs (left),
//! withdraw_closed_seat.rs, deps.rs (журнал). Настроек нет.

use std::time::Duration;

use crate::core::types::VenueId;
use crate::notify::human as h;
use crate::storage::journal::Level;

use super::engine::Core;
use super::withdraw_closed::left;
use super::withdraw_closed_seat::Seat;

/// Наименьшая пауза: у самого конца срока адаптер отвечает почти нулём.
const LEAST: Duration = Duration::from_millis(100);

/// Почему сейчас вывести нельзя. None — вывод открыт или срок не известен. Ошибок нет.
pub fn refusal(core: &Core, venue: &VenueId) -> Option<String> {
    let c = left(core, venue)?;
    Some(format!("{} закрыла вывод по частоте запросов ещё на {} с", h::venue(&venue.0), c.left.as_secs() + 1))
}

/// Ждёт, пока вывод с `venue` открыт (шапка). Принимает: ядро, биржу, что ждёт (для журнала). Возвращает: ждали ли. Ошибок нет.
pub async fn opened(core: &Core, venue: &VenueId, what: &str) -> bool {
    let mut waited = false;
    while let Some(c) = left(core, venue) {
        let seat = Seat::take(core, venue);
        let pause = (c.left + c.gap * seat.place()).max(LEAST);
        let text = format!("{what}: вывод с {} закрыт биржей — ждём {} с, попытка не потрачена (решение 731)", venue.0, pause.as_secs() + 1);
        core.inner.deps.log(Level::Warn, "core.withdraw_closed", Some(&venue.0), text, None).await;
        tokio::time::sleep(pause).await;
        waited = true;
    }
    waited
}
