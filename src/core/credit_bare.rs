//! Файл: core/credit_bare.rs
//! Что делает: решение 715 — событие поступления биржи, где есть только тикер и сумма (Binance balanceUpdate: ни сети, ни хеша).
//! У монеты, которая есть у биржи в нескольких сетях (USDT), по тикеру монету ядра не определить (venue_ticker.rs asset_back), и
//! приход своего возврата писался «внешнее изменение», а сделка ждала опроса ещё ≈10 минут (26.12.2026, MEXC → Binance).
//! Монета берётся из ожидания, только если всё сразу:
//! - у биржи ждут ровно один перевод с этим тикером, в любой сети: два и больше — решает опрос по хешу, как раньше;
//! - хеш вывода уже известен — перевод в сети;
//! - пришло ровно столько, сколько ожидалось, до последнего знака: допуска здесь нет;
//! - событие не раньше начала ожидания: изменение баланса до вывода — не его приход.
//!
//! Дальше — прежняя сверка (credit_event.rs deposit): закрывает ли событие ожидание, решает transfer.credit_by_event; закрытое по
//! событию подтверждается статусом депозита фоном (credit_mismatch.rs confirm). Не подошло — событие будит опрос по хешу (look, 736).
//! Кто вызывает: credit_event.rs (on_change). От чего зависит: credit_watch.rs (State). Настройки: нет.

use crate::core::types::{Asset, BalanceChange};

use super::credit_watch::State;

/// Что делает: монета единственного ожидания, которому событие соответствует точно (шапка). Принимает: состояние ожиданий, событие,
/// тикер из события. Возвращает: монета ядра; None — не доказано. Ошибок нет.
pub(super) fn sole(st: &State, b: &BalanceChange, ticker: &str) -> Option<Asset> {
    let mut all = st
        .list
        .values()
        .filter(|e| e.to == b.venue && e.recipient_ticker.eq_ignore_ascii_case(ticker));
    let e = all.next()?;
    let exact = all.next().is_none() && e.tx.is_some() && e.amount == b.delta && b.at >= e.since;
    exact.then(|| e.asset.clone())
}

/// Что делает: будит опрос статуса у всех ожиданий этого тикера на площадке события (решение 736): что-то пришло, чьё — покажет
/// хеш. Ничего не закрывает. Принимает: состояние ожиданий, событие, тикер из события. Ошибок нет.
pub(super) fn look(st: &State, b: &BalanceChange, ticker: &str) {
    st.list
        .values()
        .filter(|e| e.to == b.venue && e.recipient_ticker.eq_ignore_ascii_case(ticker))
        .for_each(|e| e.wake.notify_one());
}

#[cfg(test)]
#[path = "credit_bare_tests.rs"]
mod tests;
