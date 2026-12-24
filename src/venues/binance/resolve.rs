//! Файл: venues/binance/resolve.rs
//! Что делает: решение 619 — исход ордера «неизвестен» по «чем найти» из ошибки (gateway/pending.rs): GET ордера по своему
//! ID (origClientOrderId), сверка «это наш ордер» (gateway/own_op.rs: свой ID, символ, сторона, origQty, time), затем
//! обычное доведение (settle — только если он ещё не окончательный) и итог (result). Ордера по чужому или
//! неподтверждённому ответу бот не отменяет: сверка — раньше доведения. Вывод — settle.rs withdraw.
//! Не найден (−2013 «Order does not exist») — ошибка запроса, ядро спросит ещё: «не поставлен» отсюда не следует.
//! Кто вызывает: mod.rs (Venue::resolve_trade) — ядро core/outcome_resolve.rs, core/manual_own/late_ask.rs.
//! От чего зависит: order_state.rs, num.rs, errors.rs, ctx.rs, gateway/{own_op, pending}.rs.
//! Настройки: через order_state.rs (venue.order_poll_ms, venue.order_final_wait_ms), fills.rs (venue.my_trades_limit).
//!
//! Официально: Query order GET /api/v3/order (вес 4) —
//! https://github.com/binance/binance-spot-api-docs/blob/master/rest-api.md#query-order-user_data («Either orderId or
//! origClientOrderId must be sent»; поля symbol, orderId, clientOrderId, side, origQty, time). Записанного ответа нет —
//! проверено по документации.

use crate::core::types::{TradeRequest, TradeResult};
use crate::gateway::errors::GatewayResult;
use crate::gateway::own_op::{self, Seen};
use crate::gateway::pending::PendingRef;

use super::ctx::Ctx;
use super::{errors, num, order_state};

/// Что делает: окончательный итог ордера. Принимает: окружение, исходный запрос, «чем найти». Возвращает: Some(итог).
/// Ошибки: нет символа или своего ID (BadResponse); запрос, «не существует» (ядро спросит ещё); NotApplicable — запись не
/// наша; OutcomeUnknown — итог или комиссия не получены; PriceOutOfRange — как у trade.
pub async fn trade(ctx: &Ctx, req: TradeRequest, p: &PendingRef) -> GatewayResult<Option<TradeResult>> {
    let (Some(symbol), Some(client)) = (p.symbol.as_deref(), p.client_id.as_deref()) else {
        return Err(errors::bad("нет символа или своего ID ордера", &format!("{p:?}")));
    };
    let mut s = order_state::query(ctx, symbol, ("origClientOrderId", client)).await?;
    let seen = Seen {
        client: num::text_opt(&s, "clientOrderId"),
        symbol: num::text_opt(&s, "symbol"),
        side: num::text_opt(&s, "side"),
        qty: num::dec_opt(&s, "origQty")?,
        created_ms: s.get("time").and_then(serde_json::Value::as_i64),
    };
    own_op::order(&ctx.venue(), req.side, p, &seen)?;
    let id = num::text_opt(&s, "orderId").ok_or_else(|| errors::bad("нет orderId", &s.to_string()))?;
    if !order_state::is_final(&s) {
        s = order_state::settle(ctx, symbol, &id).await?;
    }
    let qty = p.sent_qty.unwrap_or(req.qty);
    order_state::result(ctx, symbol, req, &s, id, qty).await.map(Some)
}
