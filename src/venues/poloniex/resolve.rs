//! Файл: venues/poloniex/resolve.rs
//! Что делает: решение 619 — исход ордера «неизвестен» по «чем найти» из ошибки (gateway/pending.rs): Order Details по
//! своему clientOrderId (cid:), сверка «это наш ордер» (gateway/own_op.rs: свой ID, symbol, side, quantity, createTime),
//! затем обычное доведение (settle — только если он ещё не окончательный) и итог (result). Отмены до сверки нет.
//! Не найден — ошибка запроса, ядро спросит ещё: «не поставлен» отсюда не следует. Вывод — withdraw_recover.rs.
//! Кто вызывает: mod.rs (Venue::resolve_trade) — ядро core/outcome_resolve.rs, core/manual_own/late_ask.rs.
//! От чего зависит: order_state.rs, num.rs, errors.rs, ctx.rs, gateway/{own_op, pending}.rs.
//! Настройки: через order_state.rs (venue.order_poll_ms, venue.order_final_wait_ms).
//!
//! Официально: Order Details GET /orders/cid:{clientOrderId} https://api-docs.poloniex.com/spot/api/private/order — id,
//! clientOrderId, symbol, side, quantity («base units for the order»), state, createTime (мс). Записанного ответа на такой
//! запрос нет — проверено по документации.

use crate::core::types::{TradeRequest, TradeResult};
use crate::gateway::errors::GatewayResult;
use crate::gateway::own_op::{self, Seen};
use crate::gateway::pending::PendingRef;

use super::ctx::Ctx;
use super::order_state::{self, FINAL, Id};
use super::{errors, num};

/// Что делает: окончательный итог ордера. Принимает: окружение, исходный запрос, «чем найти». Возвращает: Some(итог).
/// Ошибки: нет своего ID (BadResponse); запрос, «не найден» (ядро спросит ещё); NotApplicable — запись не наша;
/// OutcomeUnknown — итог или комиссия не получены.
pub async fn trade(ctx: &Ctx, req: TradeRequest, p: &PendingRef) -> GatewayResult<Option<TradeResult>> {
    let Some(client) = p.client_id.as_deref() else {
        return Err(errors::bad("нет своего ID ордера", &format!("{p:?}")));
    };
    let mut s = order_state::query(ctx, Id::Client(client)).await?;
    let seen = Seen {
        client: num::text_opt(&s, "clientOrderId"),
        symbol: num::text_opt(&s, "symbol"),
        side: num::text_opt(&s, "side"),
        qty: num::dec_opt(&s, "quantity")?,
        created_ms: s.get("createTime").and_then(serde_json::Value::as_i64),
    };
    own_op::order(&ctx.venue(), req.side, p, &seen)?;
    let id = num::text_opt(&s, "id").ok_or_else(|| errors::bad("нет id ордера", &s.to_string()))?;
    if !num::text_opt(&s, "state").is_some_and(|st| FINAL.contains(&st.as_str())) {
        s = order_state::settle(ctx, &id).await?;
    }
    order_state::result(ctx, req, &s, id).await.map(Some)
}
