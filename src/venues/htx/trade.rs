//! Файл: venues/htx/trade.rs
//! Что делает: покупка или продажа на HTX ордером buy-ioc / sell-ioc (или limit-fok) с худшей допустимой ценой — что не
//! исполнилось сразу, снимает биржа; затем окончательное состояние и факт (количество, средняя цена, комиссия и её
//! монета — order_state.rs, order_fee.rs). Правила — order_rules.rs (та же функция у check_order, решение 134).
//! Кто вызывает: mod.rs (trade).
//! Решение 268: тот же путь постановки и итога — у рыночной продажи (market_sell.rs передаёт готовый ордер, prepared).
//! Решение 619: «чем найти» — у каждой ошибки «итог неизвестен»: исход выясняет бот (resolve.rs).
//! От чего зависит: order_rules.rs, order_state.rs, rest.rs, symbols.rs, accounts.rs, ctx.rs.
//! Настройки: через order_rules.rs и order_state.rs.
//!
//! Официально — Place a New Order POST /v1/order/orders/place https://huobiapi.github.io/docs/spot/v1/en/#place-a-new-order:
//! ответ data — order-id строкой; это приём ордера, не исполнение (итог — деталь ордера). Ответ без order-id при
//! успешном HTTP — итог неизвестен (повтор дал бы второй ордер).

use reqwest::Method;
use serde_json::Value;

use crate::core::types::{TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;

use super::accounts::SpotId;
use super::ctx::Ctx;
use super::errors::Op;
use super::symbols::Symbols;
use super::{order_rules, order_state, rest};

/// Ставит ордер и возвращает фактический результат. Ошибки: OrderRejected (правила, отказ HTX),
/// OutcomeUnknown — ордер мог быть принят, итог не получен (решение 64).
/// Решение 268: `prepared` — уже подготовленный ордер (рыночная продажа, market_sell.rs): постановка и итог — тем же
/// кодом; None — обычный лимитный ордер по правилам order_rules::ready.
pub async fn trade(
    ctx: &Ctx,
    symbols: &Symbols,
    spot: &SpotId,
    req: TradeRequest,
    prepared: Option<order_rules::Prepared>,
) -> GatewayResult<TradeResult> {
    let p = match prepared {
        Some(p) => p,
        None => order_rules::ready(ctx, symbols, spot, &req).await.map_err(|e| crate::venues::own_id::unsent(e, &req))?,
    };
    crate::venues::own_id::unchanged(&req, p.qty).map_err(|e| ctx.tag(e))?;
    let pending = found(&p, &req);
    let path = "/v1/order/orders/place";
    let placed = rest::signed(ctx, Method::POST, path, vec![], Some(p.body), Op::Trade).await;
    let placed = placed.and_then(|d| match d {
        Value::String(s) if !s.is_empty() => Ok(s),
        Value::Number(n) => Ok(n.to_string()),
        other => Err(ctx
            .tag(GatewayError::new(
                ErrorCode::OutcomeUnknown,
                None,
                format!(
                    "{}: ордер принят без order-id в ответе — итог неизвестен",
                    p.symbol
                ),
            ))
            .with_raw(other.to_string())),
    });
    let order_id = match placed {
        Ok(id) => id,
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            match order_state::recover(ctx, &p.client_oid).await {
                Some(id) => id,
                None => return Err(e.pending(pending)),
            }
        }
        Err(e) => return Err(crate::venues::own_id::refused(e, &req, super::errors::firm).pending(pending)),
    };
    crate::gateway::order_mark::placed(&order_id);
    let known = pending.with_ref(&order_id);
    let state = match order_state::settle(ctx, &order_id).await {
        Ok(s) => s,
        Err(e) => return Err(e.pending(known)),
    };
    order_state::result(ctx, req, &state, order_id, &p.received).await.map_err(|e| e.pending(known))
}

/// «Чем найти» ордер, если исход окажется неизвестен (решение 231). Ошибок нет.
fn found(p: &order_rules::Prepared, req: &TradeRequest) -> PendingRef {
    PendingRef {
        sent_at_s: Some(chrono::Utc::now().timestamp()),
        ..PendingRef::order(&p.symbol, &p.client_oid, p.qty, &req.cash).received_coin(&p.received)
    }
}

/// Решение 770: ордер обмена до отправки — те же правила и округление, что у trade; ордера нет. Возвращает: запрос со своим ID для trade и «чем найти» для
/// базы. Ошибки: как у проверки ордера — ордер не ставился.
pub async fn prepare(
    ctx: &Ctx,
    symbols: &Symbols,
    spot: &SpotId,
    req: TradeRequest,
) -> GatewayResult<(TradeRequest, PendingRef)> {
    let p = order_rules::ready(ctx, symbols, spot, &req).await?;
    let found = found(&p, &req);
    Ok(crate::venues::own_id::prepared(req, found))
}
