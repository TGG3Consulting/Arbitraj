//! Файл: venues/mexc/resolve.rs
//! Что делает: решение 231 — исход операции «неизвестен» по «чем найти» из ошибки (gateway/pending.rs): ордер — по ID
//! ордера, если был, иначе по своему newClientOrderId (order_state::recover: поиск; не найден — отмена по нему и поиск до
//! venue.order_final_wait_ms), затем обычное доведение (settle) и итог (result); вывод — по своему withdrawOrderId в
//! истории выводов (history::find), а без него — по номеру перевода и времени (history::of_transfer, решение 624).
//! Кто вызывает: mod.rs (Venue::resolve_trade, Venue::resolve_withdraw, withdrawal_status_for) — ядро core/outcome_resolve.rs.
//! От чего зависит: order_state.rs, history.rs, ctx.rs, gateway/pending.rs.
//! Настройки: через order_state.rs (venue.order_poll_ms, venue.order_final_wait_ms, venue.my_trades_limit).
//!
//! Официальная документация:
//! - GET /api/v3/order (symbol, orderId | origClientOrderId; вес 2) https://www.mexc.com/api-docs/spot-v3/spot-account-trade/query-order
//!   — «Either orderId or origClientOrderId must be sent».
//! - GET /api/v3/capital/withdraw/history — ответ содержит withdrawOrderId (history.rs).

use crate::core::types::{TradeRequest, TradeResult, Transfer, WithdrawRequest};
use crate::gateway::errors::GatewayResult;
use crate::gateway::pending::{self, PendingRef};

use super::ctx::Ctx;
use super::{errors, history, history_norm, order_state, transfers, wallet};

/// Что делает: окончательный итог ордера. Принимает: окружение, исходный запрос, «чем найти».
/// Возвращает: Some(итог); None — ордер пока не найден. Ошибки: нет символа или своего ID в PendingRef (BadResponse),
/// итог не получен (OutcomeUnknown — ядро спросит ещё), комиссия (как у trade).
pub async fn trade(
    ctx: &Ctx,
    req: TradeRequest,
    p: &PendingRef,
) -> GatewayResult<Option<TradeResult>> {
    let (Some(symbol), Some(client)) = (p.symbol.as_deref(), p.client_id.as_deref()) else {
        return Err(errors::bad(
            "нет символа или своего ID ордера",
            &format!("{p:?}"),
        ));
    };
    let order_id = match &p.venue_ref {
        Some(id) => id.clone(),
        None => match order_state::recover(ctx, symbol, client).await {
            Some(id) => id,
            None => return Ok(None),
        },
    };
    let state = order_state::settle(ctx, symbol, &order_id).await?;
    let qty = p.sent_qty.unwrap_or(req.qty);
    order_state::result(ctx, symbol, req, &state, order_id, qty)
        .await
        .map(Some)
}

/// Что делает: создан ли вывод. Принимает: окружение, исходный запрос, «чем найти». Возвращает: Some(перевод Pending
/// с ID MEXC); None — пока не найден. Ошибки: нет ни своего ID, ни времени; по номеру подходит несколько (NotApplicable).
pub async fn withdraw(
    ctx: &Ctx,
    req: WithdrawRequest,
    p: &PendingRef,
) -> GatewayResult<Option<Transfer>> {
    let since = p.sent_at_s.map(|s| s * 1000);
    let Some(client) = p.client_id.as_deref() else {
        // Решение 624: свой ID не записан — по номеру перевода и времени.
        return match since {
            Some(at) => history::of_transfer(ctx, &req, at).await,
            None => Err(errors::bad("нет своего ID вывода", &format!("{p:?}"))),
        };
    };
    Ok(history::find(ctx, client, since)
        .await
        .map(|id| pending::created(ctx.venue(), req, id)))
}

/// Статус принятого вывода по его ID и времени (вывод старше 7 дней — history.rs near). Запись найдена по ID заявки — сеть и
/// тикер заявки (history_norm.rs withdrawal), после разбора комиссии. Ошибки: как у transfers::withdrawal_status.
pub(super) async fn status_for(ctx: &Ctx, nets: &wallet::Networks, created: &Transfer) -> GatewayResult<Transfer> {
    let since = Some(created.updated_at.timestamp_millis());
    let mut sent = transfers::withdrawal_status(ctx, &created.venue_ref, since).await?;
    if let Some(history) = nets.history() {
        history.withdrawal_fee(created, &mut sent);
    }
    nets.normalize(|names, history| history_norm::withdrawal(names, history, created, &mut sent));
    Ok(sent)
}
