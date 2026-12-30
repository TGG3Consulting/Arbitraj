//! Файл: venues/own_id.rs
//! Что делает: решение 770, проект 6.3 и 6.6 — ордер со своим ID от ядра (TradeRequest.client_id). Его ставит только обмен валют возврата: ID записан в базу
//! до отправки, и после обрыва ордер ищут по нему. Один ID — один ордер: подбора цены и деления объёма внутри адаптера у такого ордера нет (band_sell.rs,
//! cut_sell.rs), новую попытку решает ядро. trade такого ордера справочник не перечитывает и другого количества не ставит. Обычный ордер — без ID от ядра: ID даёт генератор биржи, как раньше.
//! Кто вызывает: venues/<биржа>/{mod, order_rules, trade}.rs, band_sell.rs, cut_sell.rs. От чего зависит: core/types, gateway/{errors, pending, unsent}.rs.
//! Настройки: нет.

use rust_decimal::Decimal;

use crate::core::types::{TradeRequest, VenueId};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;

/// ID ордера: ядра, если он в запросе, иначе новый — `fresh`. Ошибок нет.
pub fn of(req: &TradeRequest, fresh: impl FnOnce() -> String) -> String {
    req.client_id.clone().unwrap_or_else(fresh)
}

/// Ставит ли ордер ядро со своим ID — обмен валют. Ошибок нет.
pub fn fixed(req: &TradeRequest) -> bool {
    req.client_id.is_some()
}

/// Подготовленный ордер ядру: запрос с отправляемым количеством и ID, и «чем найти». Ошибок нет.
pub fn prepared(mut req: TradeRequest, found: PendingRef) -> (TradeRequest, PendingRef) {
    req.client_id = found.client_id.clone();
    req.qty = found.sent_qty.unwrap_or(req.qty);
    (req, found)
}

/// Ордер обмена уходит с тем количеством, что записано в базе: после перезапуска его узнают по нему (gateway/own_op.rs). Принимает: запрос, количество по нынешним
/// правилам пары. Ошибки: OrderRejected — правила сменились после prepare_order, ордер не отправлен. Обычный ордер — всегда да. Цена не сверяется: в «чем
/// найти» её нет, а округление не делает её хуже предела запроса.
pub fn unchanged(req: &TradeRequest, qty: Decimal) -> GatewayResult<()> {
    if !fixed(req) || qty == req.qty {
        return Ok(());
    }
    let m = format!("{}: правила пары сменились после записи ID: записано количество {}, теперь {qty} — ордер не отправлен (решение 770)", req.asset.ticker, req.qty);
    Err(unsent(GatewayError::new(ErrorCode::OrderRejected, None, m), req))
}

/// Отказ до отправки ордера обмена — с меткой «не отправлялся» (gateway/unsent.rs): код тот же, что у отказа биржи, а искать такой ордер незачем. Обычный
/// ордер — та же ошибка без метки. Ошибок нет.
pub fn unsent(e: GatewayError, req: &TradeRequest) -> GatewayError {
    if fixed(req) { e.before_send() } else { e }
}

/// Рыночная продажа своего ID от ядра не несёт: такой ордер ушёл бы с ID, которого нет в базе. Принимает: ID площадки, запрос. Ошибки: NotApplicable — ордер не отправлен.
pub fn not_market(venue: &str, req: &TradeRequest) -> GatewayResult<()> {
    if !fixed(req) {
        return Ok(());
    }
    let m = "рыночная продажа с ID от ядра не ставится — ордер не отправлен (решение 770)";
    Err(unsent(GatewayError::new(ErrorCode::NotApplicable, Some(VenueId(venue.into())), m), req))
}

/// Отказ постановки. «Такой ID уже есть» (DuplicateOrderId) видит только обмен: ордер на бирже есть, его ищут. У обычного ордера ID каждый раз новый — отказ
/// остаётся OrderRejected, как раньше. Ошибок нет.
pub fn refused(e: GatewayError, req: &TradeRequest) -> GatewayError {
    match e.code {
        ErrorCode::DuplicateOrderId if !fixed(req) => GatewayError { code: ErrorCode::OrderRejected, ..e },
        _ => e,
    }
}
