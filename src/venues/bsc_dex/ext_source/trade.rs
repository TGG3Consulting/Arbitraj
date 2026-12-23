//! Исполнение билетов внешних источников и позднее выяснение исхода ордеров (Н9: ветки стояли в venue.rs, resolve.rs
//! и hashflow/execute.rs).
//! Кто вызывает: hashflow/execute.rs send_selected (signed — после prior()), venue.rs trade_logs (order),
//! resolve.rs trade (resolve), venue.rs (prior — до любого маршрута, pending — pending_for, spare — вывод).
//! От чего зависит: dexalot, rfq_api, pancakex, tristero, ryze, tokenlon, exec/restart_row.rs.
//! Настройки: нет.
use super::Source;
use crate::{
    core::types::{Asset, RouteMode, Side, TradeRequest, TradeResult},
    gateway::{
        errors::{ErrorCode, GatewayResult},
        pending::PendingRef,
    },
    venues::bsc_dex::{dexalot, exec::restart_row, pancakex, parts::Parts, rfq_api, ryze, tokenlon, tristero},
};
use alloy_primitives::{Address, B256};
use rust_decimal::Decimal;

/// Что делает: забирает билет источника (однократно) и исполняет его. Принимает: части, поручение, кошелёк, id билета.
/// Ошибки: NoRoute — билета нет или он уже взят; остальные — причина источника.
pub(in crate::venues::bsc_dex) async fn signed(
    p: &Parts,
    req: TradeRequest,
    who: Address,
    id: B256,
    source: Source,
) -> GatewayResult<TradeResult> {
    let absent = |text: &str| p.ctx.err(ErrorCode::NoRoute, text);
    match source {
        Source::Dexalot => {
            let ticket = p
                .dexalot
                .take(who, id)
                .ok_or_else(|| absent("Требуется новая подтверждённая заявка Dexalot"))?;
            Box::pin(dexalot::trade(p, req, &ticket)).await
        }
        Source::Api(k) => {
            let ticket = rfq_api::book(p, k)
                .take(who, id)
                .ok_or_else(|| absent("Требуется новая подписанная котировка RFQ"))?;
            Box::pin(rfq_api::trade(p, req, &ticket)).await
        }
    }
}

/// Ордер, который исполняет другой участник, с готовым билетом.
#[derive(Clone, Copy)]
pub(in crate::venues::bsc_dex) enum Order {
    PancakeX(B256),
    Tristero(B256),
}
impl Order {
    /// Что делает: билет ордера из маршрута поручения. Возвращает: None — маршрут другого рода.
    pub(in crate::venues::bsc_dex) fn of(req: &TradeRequest) -> Option<Self> {
        match req.route.as_ref()?.mode {
            RouteMode::PancakeX(Some(id)) => Some(Self::PancakeX(id)),
            RouteMode::Tristero(Some(id)) => Some(Self::Tristero(id)),
            _ => None,
        }
    }
}

/// Что делает: публикует ордер и ждёт исход по правилам источника. Ошибки: причина источника.
pub(in crate::venues::bsc_dex) async fn order(
    p: &Parts,
    req: TradeRequest,
    order: Order,
) -> GatewayResult<TradeResult> {
    match order {
        Order::PancakeX(id) => Box::pin(pancakex::execute::trade(p, req, id)).await,
        Order::Tristero(id) => Box::pin(tristero::execute::trade(p, req, id)).await,
    }
}

/// Что делает: прежний ордер этой сделки (PancakeSwap X, Tristero, Ryze) — до любого нового маршрута; у продажи ещё —
/// что монета не под живой подписью Tristero другой сделки. Ордеров нет — без базы и сети. Возвращает: None — путь
/// свободен. Ошибки: OutcomeUnknown — исход прежнего ордера не решён; InsufficientBalance — монета занята.
pub(in crate::venues::bsc_dex) async fn prior(p: &Parts, req: &TradeRequest) -> GatewayResult<Option<TradeResult>> {
    if let Some(done) = pancakex::recovery::prior(p, req).await? {
        return Ok(Some(done));
    }
    if let Some(done) = Box::pin(tristero::prior::prior(p, req)).await? {
        return Ok(Some(done));
    }
    if req.side == Side::Sell {
        spare(p, &req.asset, req.qty).await?;
    }
    ryze::recovery::prior(p, req).await
}

/// Что делает: хватает ли монеты сверх живых подписей (продажа, вывод) — tristero/prior.rs spare.
pub(in crate::venues::bsc_dex) async fn spare(p: &Parts, a: &Asset, qty: Decimal) -> GatewayResult<()> {
    Box::pin(tristero::prior::spare(p, a, qty)).await
}

/// Что делает: запрос и «чем найти» сделки после перезапуска: ордер Tristero (транзакции кошелька у него нет), иначе —
/// строка попыток кошелька. Возвращает: None — ничего не записано. Ошибки: учёт не прочитан.
pub(in crate::venues::bsc_dex) async fn pending(p: &Parts, deal: &str) -> GatewayResult<Option<(TradeRequest, PendingRef)>> {
    if let Some(found) = tristero::prior::pending(p, deal).await? {
        return Ok(Some(found));
    }
    let row = restart_row::pending(&p.ctx, deal).await?;
    if row.is_none() {
        tristero::prior::complete(p)?;
    }
    Ok(row)
}

/// Что делает: исход ранее записанного ордера по «чем найти». Возвращает: None — запись не этих источников (решает
/// вызывающий); Some(Ok(None)) — исхода ещё нет. Tokenlon без своего исхода тоже отдаёт None, как и прежде.
pub(in crate::venues::bsc_dex) async fn resolve(
    p: &Parts,
    req: &TradeRequest,
    pend: &PendingRef,
) -> Option<GatewayResult<Option<TradeResult>>> {
    let has = |name: &str| pend.parse.as_ref().is_some_and(|v| v.get(name).is_some());
    if has("tokenlon") {
        match Box::pin(tokenlon::recovery::recover(p, req, pend)).await {
            Ok(None) => {}
            done => return Some(done),
        }
    }
    if has("pancakex") {
        return Some(Box::pin(pancakex::recovery::reconcile(p, req.clone(), pend)).await);
    }
    if has("tristero") {
        return Some(Box::pin(tristero::recovery::reconcile(p, req.clone(), pend)).await);
    }
    if ryze::ledger::Marker::read(pend).is_some() {
        return Some(Box::pin(ryze::recovery::reconcile(p, req.clone(), pend)).await);
    }
    None
}
