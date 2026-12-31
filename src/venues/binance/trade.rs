//! Файл: venues/binance/trade.rs
//! Что делает: покупка или продажа на Binance лимитным ордером IOC (или FOK) с худшей допустимой ценой — что не
//! исполнилось сразу, снимает биржа (статус EXPIRED). Итог берётся из ответа FULL (status, executedQty,
//! cummulativeQuoteQty, fills с комиссией); если ответ не окончательный — опрос и отмена (order_state.rs).
//! Правила пары — order_rules::ready: та же функция у проверки без исполнения (решение 134). Пробного ордера перед
//! настоящим (покупка и продажа) нет — решение 412: он только в проверке без исполнения (order_rules::check).
//! Кто вызывает: mod.rs (trade из контракта).
//! Решение 539: запись своего ID ордера в журнал шага денежного круга до отправки и «чем найти» у ошибки «итог
//! неизвестен» в круге удалены (шаг круга никто не ставит); сверка ордера по своему ID — settle.rs (бронь cash_order).
//! Решение 619: «чем найти» снова у каждой ошибки «итог неизвестен» — исход выясняет бот (resolve.rs).
//! Решение 662: продажа истекла без исполнения по правилу исполнения PRICE_RANGE — OrderNotFilled с причиной (range_cut),
//! рыночный ордер вдогонку не уходит: у Binance он подчинён тому же правилу.
//! Решение 268: тот же путь постановки и итога — у рыночной продажи (market_sell.rs передаёт готовый ордер, prepared).
//! От чего зависит: order_rules.rs, order_state.rs, rest.rs, num.rs, ctx.rs, symbols.rs.
//! Настройки: venue.order_time_in_force [binance]; сроки итога — order_state.rs;
//! venue.my_trades_limit — fills.rs (все проверяются до отправки).
//!
//! Официально: POST /api/v3/order (вес 1, «Unfilled order count: 1») — ответ FULL: orderId, status, origQty,
//! executedQty, cummulativeQuoteQty, fills[] (price, qty, commission, commissionAsset); 5XX и −1007 TIMEOUT — «execution
//! status unknown» → поиск по origClientOrderId (order_state.rs::recover).
//! Решение 263 (Тигран 13.11): expiryReason — условное поле ответа ордера «When an order has expired» (rest-api.md
//! «Conditional fields in Order Responses», enums.md «Expiry Reasons»; CHANGELOG 2026-05-06 «Order query responses may
//! include an expiryReason field») — в журнал venue.order (expiry_note); логика исполнения не меняется.

use reqwest::Method;
use serde_json::Value;

use crate::core::types::{Side, TradeRequest, TradeResult, TradeStatus};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;
use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::errors::Op;
use super::symbols::Symbols;
use super::{num, order_rules, order_state, rest};

/// Ставит ордер и возвращает фактический результат (пробного ордера нет — решение 412). Ошибки: OrderRejected
/// (правила, отказ Binance),
/// InsufficientBalance, OrderNotFilled (продажа снята правилом PRICE_RANGE, range_cut), OutcomeUnknown — ордер мог быть принят, итог не получен (решение 64).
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
    // Решение 619: «чем найти» — к любому «итог неизвестен» ниже (resolve.rs).
    let pending = found(&p, &req);
    let market = p.params.iter().any(|(k, v)| *k == "type" && v == "MARKET");
    let placed = rest::signed(ctx, Method::POST, "/api/v3/order", p.params, Op::Trade).await;
    // HTTP успешен, а orderId нет — итог неизвестен (повтор дал бы второй ордер).
    let placed = placed.and_then(|r| match num::text_opt(&r, "orderId") {
        Some(id) => Ok((id, r)),
        None => Err(ctx
            .tag(GatewayError::new(
                ErrorCode::OutcomeUnknown,
                None,
                format!(
                    "{}: ордер принят без orderId в ответе — итог неизвестен",
                    p.symbol
                ),
            ))
            .with_raw(r.to_string())),
    });
    let (order_id, reply) = match placed {
        Ok((id, r)) => (id, Some(r)),
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            match order_state::recover(ctx, &p.symbol, &p.client_id).await {
                Some(id) => (id, None),
                None => return Err(e.pending(pending)),
            }
        }
        Err(e) => return Err(crate::venues::own_id::refused(e, &req, super::errors::firm).pending(pending)),
    };
    crate::gateway::order_mark::placed(&order_id);
    let state = match reply {
        Some(r) if order_state::is_final(&r) => r,
        _ => order_state::settle(ctx, &p.symbol, &order_id)
            .await
            .map_err(|e| e.pending(pending.with_ref(&order_id)))?,
    };
    if let Some(m) = expiry_note(&p.symbol, &order_id, &state) {
        ctx.log(Level::Info, "venue.order", m).await;
    }
    let known = pending.with_ref(&order_id);
    let done = order_state::result(ctx, &p.symbol, req, &state, order_id, p.qty)
        .await
        .map_err(|e| e.pending(known))?;
    match range_cut(&p.symbol, &done, &state, market) {
        Some(m) => Err(ctx
            .tag(GatewayError::new(ErrorCode::OrderNotFilled, None, m).out_of_range())
            .with_raw(state.to_string())),
        None => Ok(done),
    }
}

/// Причина истечения «цена вне диапазона исполнения» (enums.md «Expiry Reasons»).
const PRICE_RANGE: &str = "EXECUTION_RULE_PRICE_RANGE_EXCEEDED";

/// Что делает: решение 662 — текст причины, когда ордер ПРОДАЖИ истёк без исполнения по правилу PRICE_RANGE. Правило
/// действует на любой taker-ордер, исключения для MARKET нет
/// (https://github.com/binance/binance-spot-api-docs/blob/master/faqs/price_range_execution_rules.md). Принимает: символ, итог,
/// ответ ордера, рыночный ли ордер. Возвращает: текст; None — покупка, есть исполнение или другая причина. Ошибок нет.
pub fn range_cut(symbol: &str, r: &TradeResult, s: &Value, market: bool) -> Option<String> {
    let field = |f: &str| s.get(f).and_then(Value::as_str);
    let cut = r.request.side == Side::Sell
        && r.status == TradeStatus::NotFilled
        && field("status") == Some("EXPIRED")
        && field("expiryReason") == Some(PRICE_RANGE);
    let (kind, tail) = if market {
        ("рыночный ордер", "")
    } else {
        ("ордер", ", рыночный ордер под то же правило не отправляем")
    };
    cut.then(|| {
        format!(
            "Binance {symbol}: {kind} {} истёк без исполнения — цена вне разрешённого биржей диапазона ({PRICE_RANGE}){tail}",
            r.venue_ref
        )
    })
}

/// Что делает: решение 263 — строка журнала о причине истечения ордера по полю expiryReason (enums.md «Expiry
/// Reasons»: UNFILLED_IOC_QUANTITY_EXPIRED, INSUFFICIENT_LIQUIDITY, EXECUTION_RULE_PRICE_RANGE_EXCEEDED и др.; NONE —
/// «The order has not expired»). Значение — как прислал Binance. Принимает: символ, orderId, ответ ордера.
/// Возвращает: текст; None — поля нет, оно пустое или NONE. Ошибок нет.
pub fn expiry_note(symbol: &str, order_id: &str, s: &Value) -> Option<String> {
    let why = s.get("expiryReason").and_then(Value::as_str)?.trim();
    if why.is_empty() || why == "NONE" {
        return None;
    }
    let st = s.get("status").and_then(Value::as_str).unwrap_or_default();
    let q = |f: &str| s.get(f).and_then(Value::as_str).unwrap_or("?").to_string();
    Some(format!(
        "Binance {symbol}: ордер {order_id} ({st}) не исполнился до конца, expiryReason {why} (исполнено {} из {})",
        q("executedQty"),
        q("origQty")
    ))
}

/// «Чем найти» ордер, если исход окажется неизвестен (решение 231). Ошибок нет.
fn found(p: &order_rules::Prepared, req: &TradeRequest) -> PendingRef {
    PendingRef {
        sent_at_s: Some(chrono::Utc::now().timestamp()),
        ..PendingRef::order(&p.symbol, &p.client_id, p.qty, &req.cash)
    }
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
