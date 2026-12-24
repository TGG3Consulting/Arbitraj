//! Файл: venues/htx/resolve.rs
//! Что делает: решение 619 — исход ордера «неизвестен» по «чем найти» из ошибки (gateway/pending.rs): деталь ордера по
//! своему client-order-id, сверка «это наш ордер» (gateway/own_op.rs: свой ID, symbol, сторона из type, amount,
//! created-at), затем обычное доведение (settle — только если он ещё не окончательный) и итог (result). Отмены до сверки
//! нет. Не найден — ошибка запроса (base-record-invalid), ядро спросит ещё: «не поставлен» отсюда не следует.
//! Вывод — transfers.rs recover_settlement.
//! Кто вызывает: mod.rs (Venue::resolve_trade) — ядро core/outcome_resolve.rs, core/manual_own/late_ask.rs.
//! От чего зависит: order_state.rs, num.rs, errors.rs, ctx.rs, gateway/{own_op, pending}.rs.
//! Настройки: через order_state.rs (venue.order_poll_ms, venue.order_final_wait_ms).
//!
//! Официально (https://huobiapi.github.io/docs/spot/v1/en/, «Get the Order Detail of an Order (based on client order ID)»
//! GET /v1/order/orders/getClientOrder): поля id, client-order-id, symbol, amount, created-at, type, state; «If multiple
//! orders use the same clientOrderId, the latest order … will be returned», уникальность HTX больше не проверяет —
//! поэтому время и сумма обязательны. Законченный ордер виден 2 часа, прочие — 8 часов. Записанного ответа нет —
//! проверено по документации.

use crate::core::types::{TradeRequest, TradeResult};
use crate::gateway::errors::GatewayResult;
use crate::gateway::own_op::{self, Seen};
use crate::gateway::pending::PendingRef;

use super::ctx::Ctx;
use super::order_state::{self, FINAL, Id};
use super::{errors, num};

/// Что делает: окончательный итог ордера. Принимает: окружение, исходный запрос, «чем найти». Возвращает: Some(итог).
/// Ошибки: нет своего ID или монеты получения (BadResponse); запрос, «не найден» (ядро спросит ещё); NotApplicable —
/// запись не наша; OutcomeUnknown — итог или комиссия не получены.
pub async fn trade(ctx: &Ctx, req: TradeRequest, p: &PendingRef) -> GatewayResult<Option<TradeResult>> {
    let (Some(client), Some(received)) = (p.client_id.as_deref(), p.received.as_deref()) else {
        return Err(errors::bad("нет своего ID ордера или монеты получения", &format!("{p:?}")));
    };
    let mut s = order_state::query(ctx, Id::Client(client)).await?;
    let seen = Seen {
        client: num::text_opt(&s, "client-order-id"),
        symbol: num::text_opt(&s, "symbol"),
        side: num::text_opt(&s, "type").and_then(|t| t.split('-').next().map(str::to_string)),
        qty: num::dec_opt(&s, "amount")?,
        created_ms: s.get("created-at").and_then(serde_json::Value::as_i64),
    };
    own_op::order(&ctx.venue(), req.side, p, &seen)?;
    let id = num::text_opt(&s, "id").ok_or_else(|| errors::bad("нет id ордера", &s.to_string()))?;
    if !num::text_opt(&s, "state").is_some_and(|st| FINAL.contains(&st.as_str())) {
        s = order_state::settle(ctx, &id).await?;
    }
    order_state::result(ctx, req, &s, id, received).await.map(Some)
}
