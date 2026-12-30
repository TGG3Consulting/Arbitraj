//! Файл: venues/own_id.rs
//! Что делает: решение 770, проект 6.3 и 6.6 — ордер со своим ID от ядра (TradeRequest.client_id). Его ставит только обмен валют возврата: ID записан в базу
//! до отправки, и после обрыва ордер ищут по нему. Один ID — один ордер: подбора цены и деления объёма внутри адаптера у такого ордера нет (band_sell.rs,
//! cut_sell.rs), новую попытку решает ядро. Обычный ордер — без ID от ядра: ID даёт генератор биржи, как раньше.
//! Кто вызывает: venues/<биржа>/{order_rules, trade}.rs, band_sell.rs, cut_sell.rs. От чего зависит: core/types, gateway/{errors, pending}.rs.
//! Настройки: нет.

use crate::core::types::TradeRequest;
use crate::gateway::errors::{ErrorCode, GatewayError};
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

/// Отказ постановки. «Такой ID уже есть» (DuplicateOrderId) видит только обмен: ордер на бирже есть, его ищут. У обычного ордера ID каждый раз новый — отказ
/// остаётся OrderRejected, как раньше. Ошибок нет.
pub fn refused(e: GatewayError, req: &TradeRequest) -> GatewayError {
    match e.code {
        ErrorCode::DuplicateOrderId if !fixed(req) => GatewayError { code: ErrorCode::OrderRejected, ..e },
        _ => e,
    }
}
