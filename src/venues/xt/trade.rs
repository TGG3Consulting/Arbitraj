//! Файл: venues/xt/trade.rs
//! Что делает: покупка или продажа на XT.com лимитным ордером IOC (или FOK) с худшей допустимой ценой — что не
//! исполнилось сразу, снимает биржа. Ответ постановки — только orderId; итог — запросом ордера (order_state.rs).
//! Правила пары — order_rules.rs: та же функция у проверки без исполнения (решение 134).
//! Кто вызывает: mod.rs (trade из контракта).
//! Решение 268: тот же путь постановки и итога — у рыночной продажи (market_sell.rs передаёт готовый ордер, prepared).
//! От чего зависит: order_rules.rs, order_state.rs, rest.rs, num.rs, ctx.rs, symbols.rs.
//! Настройки: venue.order_time_in_force, venue.order_test_first [xt]; сроки итога — order_state.rs (все проверяются до
//! отправки).
//!
//! Официально: POST /v4/order (https://doc.xt.com/docs/spot/Order/SubmitOrder, 20/s/apikey) — тело JSON, ответ result {orderId,
//! ip}; 5XX, COMMON_002/003 и обрыв — итог неизвестен → поиск по clientOrderId (order_state.rs::recover).

use reqwest::Method;

use crate::core::types::{TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;

use super::ctx::Ctx;
use super::errors::Op;
use super::symbols::Symbols;
use super::{num, order_rules, order_state, rest};

/// Ставит ордер и возвращает фактический результат. Ошибки: OrderRejected (правила, отказ XT), InsufficientBalance,
/// OutcomeUnknown — ордер мог быть принят, итог не получен (решение 64).
/// Решение 268: `prepared` — уже подготовленный ордер (рыночная продажа, market_sell.rs): постановка и итог — тем же
/// кодом; None — обычный лимитный ордер по правилам order_rules::ready.
pub async fn trade(
    ctx: &Ctx,
    symbols: &Symbols,
    req: TradeRequest,
    prepared: Option<order_rules::Prepared>,
) -> GatewayResult<TradeResult> {
    let p = match prepared {
        Some(p) => p,
        None => order_rules::ready(ctx, symbols, &req).await.map_err(|e| crate::venues::own_id::unsent(e, &req))?,
    };
    crate::venues::own_id::unchanged(&req, p.qty).map_err(|e| ctx.tag(e))?;
    let pending = found(&p, &req);
    crate::gateway::settlement_intent::before_send(&pending).await.map_err(|e| crate::venues::own_id::unsent(e, &req))?;
    let placed = rest::signed(
        ctx,
        Method::POST,
        "/v4/order",
        vec![],
        Some(p.body),
        Op::Trade,
    )
    .await;
    // HTTP успешен, а orderId нет — итог неизвестен (повтор дал бы второй ордер).
    let placed = placed.and_then(|r| {
        num::text_opt(&r, "orderId").ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::OutcomeUnknown,
                None,
                format!(
                    "{}: ордер принят без orderId в ответе — итог неизвестен",
                    p.symbol
                ),
            ))
            .with_raw(r.to_string())
        })
    });
    // Решение 231: «чем найти» — к любому «итог неизвестен» ниже (ядро выяснит исход само, outcome_resolve.rs).

    let order_id = match placed {
        Ok(id) => id,
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            match order_state::recover(ctx, &p.client_id).await {
                Some(id) => id,
                None => return Err(e.pending(pending)),
            }
        }
        Err(e) => return Err(crate::venues::own_id::refused(super::errors::exact(e, &req), &req, super::errors::firm).pending(pending)),
    };
    crate::gateway::order_mark::placed(&order_id);
    let by_id = pending.with_ref(&order_id);
    let state = order_state::settle(ctx, &order_id)
        .await
        .map_err(|e| e.pending(by_id.clone()))?;
    order_state::result(req, &state, order_id, p.qty).map_err(|e| e.pending(by_id))
}

/// «Чем найти» ордер, если исход окажется неизвестен (решение 231). Ошибок нет.
fn found(p: &order_rules::Prepared, req: &TradeRequest) -> PendingRef {
    PendingRef::order(&p.symbol, &p.client_id, p.qty, &req.cash)
}

/// Решение 770: ордер обмена до отправки — те же правила и округление, что у trade; ордера нет. Возвращает: запрос со своим ID для trade и «чем найти» для
/// базы. Ошибки: как у проверки ордера — ордер не ставился.
pub async fn prepare(
    ctx: &Ctx,
    symbols: &Symbols,
    req: TradeRequest,
) -> GatewayResult<(TradeRequest, PendingRef)> {
    let p = order_rules::ready(ctx, symbols, &req).await?;
    let found = found(&p, &req);
    Ok(crate::venues::own_id::prepared(req, found))
}
