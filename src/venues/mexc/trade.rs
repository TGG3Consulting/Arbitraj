//! Файл: venues/mexc/trade.rs
//! Что делает: покупка или продажа на MEXC ордером IMMEDIATE_OR_CANCEL с худшей допустимой ценой (что не исполнилось
//! сразу — снимает биржа) и проверкой факта (количество, средняя цена, комиссия — order_state.rs).
//! Правила пары, округление, пределы — order_rules::ready: та же функция у проверки ордера без исполнения перед
//! покупкой (решение 134). Пробного ордера перед настоящим (покупка и продажа) нет — решение 412 (Тигран 19.11): он
//! только в проверке без исполнения (order_rules::check, venue.order_test_first).
//! Кто вызывает: mod.rs (trade из контракта).
//! Решение 539: запись своего ID ордера в журнал шага денежного круга до POST удалена (шаг круга никто не ставит);
//! сверка ордера по своему ID — settle_order.rs (бронь cash_order).
//! Решение 268: тот же путь постановки и итога — у рыночной продажи (market_sell.rs передаёт готовый ордер, prepared).
//! От чего зависит: order_rules.rs (правила), rest.rs, symbols.rs, num.rs, ctx.rs, order_state.rs.
//! Настройки: venue.order_type [mexc] (в orderTypes пары; IOC/FOK — при LIMIT, решение 133);
//! ожидание итога — order_state.rs, venue.my_trades_limit — fills.rs (проверяются до отправки).
//!
//! Официальная документация:
//! - POST /api/v3/order https://www.mexc.com/api-docs/spot-v3/spot-account-trade/new-order — symbol, side, type,
//!   quantity, price, newClientOrderId; «Rate limit: Shared with the cancel order endpoint, 12 requests/second»;
//!   ответ — orderId без статуса и исполнения (итог — запросом ордера).
//! - Типы ордера https://www.mexc.com/api-docs/spot-v3/public-api-definitions — LIMIT, MARKET, LIMIT_MAKER,
//!   IMMEDIATE_OR_CANCEL, FILL_OR_KILL (параметра timeInForce нет: IOC — это type).
//!
//! Фильтр PERCENT_PRICE_BY_SIDE (exchangeInfo): лимитная цена не дальше заданного процента от последней сделки —
//! последней цены у нас нет; нарушение — отказ MEXC (OrderRejected), деньги не двигаются.

use reqwest::Method;

use crate::core::types::{TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;

use super::ctx::Ctx;
use super::errors::Op;
use super::symbols::Symbols;
use super::{num, order_rules, order_state, rest};

/// Ставит ордер и возвращает фактический результат. Правила и настройки — order_rules::ready (та же функция, что у
/// проверки ордера без исполнения перед покупкой, решение 134); пробного ордера нет (решение 412). Ошибки:
/// OrderRejected (пара не торгуется, сумма вне пределов, отказ MEXC), OutcomeUnknown — ордер мог быть принят, итог не
/// получен (решение 64) — с «чем найти» (свой ID, ID ордера, если был; решение 231).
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
    let placed = rest::signed(ctx, Method::POST, "/api/v3/order", p.params, Op::Trade).await;
    // Решение 118, А-🟠3: HTTP успешен, а orderId нет — итог неизвестен (не обычный сбой: повтор дал бы второй ордер).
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
    // Решение 231: «чем найти» (pending) — к любому «итог неизвестен» ниже (ядро выяснит исход само, outcome_resolve.rs).
    let order_id = match placed {
        Ok(id) => id,
        // Итог неизвестен — поиск по своему ID; не найден — отмена по нему и снова поиск (А-🟠4).
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            match order_state::recover(ctx, &p.symbol, &p.client_id).await {
                Some(id) => id,
                None => return Err(e.pending(pending)),
            }
        }
        Err(e) => return Err(crate::venues::own_id::refused(e, &req, super::errors::firm).pending(pending)),
    };
    crate::gateway::order_mark::placed(&order_id);
    let by_id = pending.with_ref(&order_id);
    let state = order_state::settle(ctx, &p.symbol, &order_id)
        .await
        .map_err(|e| e.pending(by_id.clone()))?;
    order_state::result(ctx, &p.symbol, req, &state, order_id, p.qty)
        .await
        .map_err(|e| e.pending(by_id))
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
