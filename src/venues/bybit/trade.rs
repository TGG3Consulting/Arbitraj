//! Файл: venues/bybit/trade.rs
//! Что делает: покупка или продажа на Bybit лимитным ордером с худшей допустимой ценой и сроком IOC/FOK (что не
//! исполнилось сразу — снимает биржа), проверка факта: исполнено cumExecQty, средняя цена cumExecValue / cumExecQty,
//! комиссия и её монета (fills.rs). Правила — order_rules::ready (та же функция у check_order, решение 134).
//! Кто вызывает: mod.rs (trade из контракта).
//! Решение 268: тот же путь постановки и итога — у рыночной продажи (market_sell.rs передаёт готовый ордер, prepared).
//! От чего зависит: order_rules.rs, order_state.rs, fills.rs, rest.rs, num.rs, ctx.rs, symbols.rs.
//! Настройки: через order_rules.rs, order_state.rs, fills.rs.
//!
//! Официальная документация «Place Order» POST /v5/order/create https://bybit-exchange.github.io/docs/v5/order/create-order
//! — ответ result.orderId, result.orderLinkId; «This request is asynchronous so please use the websocket to confirm the
//! order status» — итог берётся из потока или запросом (order_state.rs). Поля итога — Get Open & Closed Orders:
//! cumExecQty, cumExecValue, qty, orderStatus, rejectReason.
//! Расчётный круг Base (USDCUSDT): свой orderLinkId сохраняется до POST (gateway/settlement_intent.rs before_send),
//! cumExecValue окончательной записи передаётся ядру как точный оборот (note_gross); сверка — settlement.rs.

use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::{Side, TradeRequest, TradeResult, TradeStatus};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;

use super::ctx::Ctx;
use super::errors::Op;
use super::symbols::Symbols;
use super::{fills, num, order_rules, order_state, rest};

/// Ставит ордер и возвращает фактический результат. Ошибки: OrderRejected (правила, отказ Bybit, Rejected без
/// исполнения), OutcomeUnknown — ордер мог быть принят, итог не получен (решение 64).
/// Решение 268: `prepared` — уже подготовленный ордер (рыночная продажа, market_sell.rs): постановка и итог — тем же
/// кодом; None — обычный лимитный ордер по правилам order_rules::ready.
pub async fn trade(
    ctx: &Ctx,
    symbols: &Symbols,
    req: TradeRequest,
    prepared: Option<order_rules::Prepared>,
) -> GatewayResult<TradeResult> {
    // Готовый ордер передаёт только рыночная продажа (market_sell.rs) — предел цены у неё не подбирается.
    let limit_sale = prepared.is_none() && req.side == Side::Sell;
    let p = match prepared {
        Some(p) => p,
        None => order_rules::ready(ctx, symbols, &req).await.map_err(|e| crate::venues::own_id::unsent(e, &req))?,
    };
    crate::venues::own_id::unchanged(&req, p.qty).map_err(|e| ctx.tag(e))?;
    // Решение 231: «чем найти» — отправленное (округлённое) количество p.qty (gateway/pending.rs: sent_qty) и время
    // отправки. Расчётный круг Base: свой orderLinkId сохраняется ДО POST (settlement_intent::before_send; вне
    // расчётного шага ничего не делает) — после потери ответа ордер сверяется только чтением (settlement.rs).
    let pending = found(&p, &req);
    crate::gateway::settlement_intent::before_send(&pending).await.map_err(|e| crate::venues::own_id::unsent(e, &req))?;
    let placed = rest::post(ctx, "/v5/order/create", &p.body, Op::Trade).await;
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
            match order_state::recover(ctx, &p.symbol, &p.link_id).await {
                Some(id) => id,
                None => return Err(e.pending(pending)),
            }
        }
        Err(e) => return Err(crate::venues::own_id::refused(super::errors::exact(e, &req), &req, super::errors::firm).pending(pending)),
    };
    crate::gateway::order_mark::placed(&order_id);
    let state = order_state::settle(ctx, &p.symbol, &order_id).await;
    let (out, cut) = match state {
        Ok(s) => {
            let cut = limit_sale.then(|| risk_cut(&order_id, &s)).flatten();
            (result(ctx, req, &s, order_id.clone()).await, cut)
        }
        Err(e) => (Err(e), None),
    };
    ctx.private.forget(&order_id);
    let done = out.map_err(|e| e.pending(pending.with_ref(&order_id)))?;
    match cut {
        Some(e) => Err(ctx.tag(e)),
        None => Ok(done),
    }
}

/// Причина отказа «цена за риск-пределом» (https://bybit-exchange.github.io/docs/v5/enum#rejectreason).
pub const RISK_LIMIT: &str = "EC_ReachRiskPriceLimit";

/// Что делает: решение 688 — лимитную продажу биржа приняла и сняла без исполнения, потому что цена за риск-пределом. Для ядра это
/// по-прежнему «не исполнился» (OrderNotFilled — в этот код trade_ops.rs переводит и обычный нулевой итог); причину по сырому ответу
/// узнаёт errors.rs low, и venues/band_sell.rs подбирает цену. Принимает: orderId, окончательную запись ордера. Возвращает:
/// ошибку; None — другой статус, другая причина или есть исполнение. Ошибок нет.
pub fn risk_cut(order_id: &str, s: &Value) -> Option<GatewayError> {
    let is = |f: &str, v: &str| num::text_opt(s, f).as_deref() == Some(v);
    let empty = num::dec(s, "cumExecQty").is_ok_and(|q| q.is_zero());
    (empty && is("orderStatus", "Cancelled") && is("rejectReason", RISK_LIMIT)).then(|| {
        let m = format!("Bybit: ордер {order_id} снят биржей без исполнения — цена продажи за риск-пределом ({RISK_LIMIT})");
        GatewayError::new(ErrorCode::OrderNotFilled, None, m).with_raw(s.to_string())
    })
}

/// Результат ядра по окончательной записи ордера. Ошибки: OrderRejected (Rejected без исполнения), BadResponse,
/// OutcomeUnknown (комиссия не подтверждена).
pub async fn result(
    ctx: &Ctx,
    req: TradeRequest,
    s: &Value,
    order_id: String,
) -> GatewayResult<TradeResult> {
    let filled = num::dec(s, "cumExecQty")?;
    let status_text = num::text_opt(s, "orderStatus").unwrap_or_default();
    if status_text == "Rejected" && filled.is_zero() {
        let why = num::text_opt(s, "rejectReason").unwrap_or_default();
        return Err(ctx.tag(
            GatewayError::new(
                ErrorCode::OrderRejected,
                None,
                format!("Bybit: ордер {order_id} отклонён ({why})"),
            )
            .with_raw(s.to_string()),
        ));
    }
    let orig = num::dec(s, "qty")?;
    let reported = num::dec_opt(s, "cumExecValue")?;
    // Расчётный круг Base: точный оборот в котируемой монете — cumExecValue («Cumulative executed order value») той же
    // окончательной записи; нет поля — ядро получит «итог неизвестен» (settlement_intent::capture). Вне расчётного шага
    // ничего не делает.
    crate::gateway::settlement_intent::note_gross(reported);
    let value = reported.unwrap_or_default();
    let status = if filled.is_zero() {
        TradeStatus::NotFilled
    } else if filled < orig {
        TradeStatus::PartiallyFilled
    } else {
        TradeStatus::Filled
    };
    let avg = if filled.is_zero() {
        Decimal::ZERO
    } else {
        value / filled
    };
    let fees = if filled.is_zero() {
        vec![]
    } else {
        fills::commission(ctx, &order_id, filled, s).await?
    };
    Ok(TradeResult {
        request: req,
        status,
        filled_qty: filled,
        avg_price: avg,
        fees,
        venue_ref: order_id,
        chain: None,
        finished_at: Utc::now(),
        executor: None,
    })
}

/// «Чем найти» ордер, если исход окажется неизвестен (решение 231). Ошибок нет.
fn found(p: &order_rules::Prepared, req: &TradeRequest) -> PendingRef {
    PendingRef {
        sent_at_s: Some(Utc::now().timestamp()),
        ..PendingRef::order(&p.symbol, &p.link_id, p.qty, &req.cash)
    }
}

/// Решение 770: ордер обмена до отправки — те же правила и округление, что у trade; ордера нет. Возвращает: запрос со своим ID для trade и «чем найти» для
/// базы. Ошибки: как у проверки ордера — ордер не ставился.
pub async fn prepare(
    ctx: &Ctx,
    symbols: &Symbols,
    req: TradeRequest,
) -> GatewayResult<(TradeRequest, PendingRef)> {
    let p = order_rules::prepare(ctx, symbols, &req).await?;
    let found = found(&p, &req);
    Ok(crate::venues::own_id::prepared(req, found))
}
