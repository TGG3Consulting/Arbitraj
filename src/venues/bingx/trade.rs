//! Файл: venues/bingx/trade.rs
//! Что делает: покупка или продажа на BingX лимитным ордером с худшей допустимой ценой
//! и проверкой фактического исполнения (количество, средняя цена, комиссия).
//! Кто вызывает: mod.rs (trade из контракта).
//! Решение 268: тот же путь постановки и итога — у рыночной продажи (market_sell.rs передаёт готовый ордер, prepared).
//! От чего зависит: order_rules.rs (правила пары — общие с проверкой ордера без исполнения, решение 134), rest.rs,
//! symbols.rs, num.rs, ctx.rs, gateway/patience.rs.
//! Настройки: venue.order_time_in_force (например IOC — что не исполнилось сразу, отменяется биржей);
//! ожидание итога и отмена остатка — order_state.rs; их сроки (venue.order_poll_ms, venue.order_final_wait_ms) —
//! решение 398: читаются здесь ДО постановки ордера, не задана — ордера нет.
//!
//! Официальная документация:
//! - POST /openApi/spot/v1/trade/order — symbol, side (BUY/SELL), type (LIMIT), quantity, price,
//!   timeInForce (PostOnly, GTC, IOC, FOK), newClientOrderId (буквы, цифры, «_», 1–40 символов).
//! - GET /openApi/spot/v1/trade/query — symbol, orderId; ответ: executedQty, cummulativeQuoteQty,
//!   status, fee, feeAsset, avgPrice (order_state.rs).
//!
//! Округление и пределы (stepSize, tickSize, minQty/maxQty, minNotional/maxNotional) — order_rules.rs.

use std::time::Duration;

use reqwest::Method;

use crate::core::types::{TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::patience;
use crate::gateway::pending::PendingRef;

use super::ctx::Ctx;
use super::errors::Op;
use super::symbols::Symbols;
use super::{num, order_rules, order_state, rest};

/// Округление до шага — order_rules.rs (здесь — для прежних вызовов, tests/bingx_real_data.rs).
pub use super::order_rules::round;

/// Ставит ордер и возвращает фактический результат. Правила пары — order_rules::ready (та же функция, что у
/// проверки ордера без исполнения перед покупкой, решение 134).
/// Ждёт окончательного состояния ордера; не дождался — отменяет остаток (правило Тиграна:
/// не исполнился — отменяем, больше не пробуем) и возвращает то, что реально исполнилось.
/// Ошибки: NotConfigured — не задан срок ожидания итога (решение 398: до постановки, ордера нет);
/// OrderRejected (пара не торгуется, количество или сумма вне пределов, отказ BingX),
/// OutcomeUnknown — ордер мог быть принят, итог не получен или ответ без orderId (ядро не повторяет, решение 64;
/// «чем найти» — решение 231).
/// Решение 268: `prepared` — уже подготовленный ордер (рыночная продажа, market_sell.rs): постановка и итог — тем же
/// кодом; None — обычный лимитный ордер по правилам order_rules::ready.
/// Решение 684: готовый ордер не ждёт паузу площадки — пауза идёт, значит RateLimited сразу и ордера нет: у рыночной
/// продажи нет предела цены, после ожидания она ушла бы по чужой цене. Лимитный ждёт, как раньше: его цену держит лимит.
pub async fn trade(
    ctx: &Ctx,
    symbols: &Symbols,
    req: TradeRequest,
    prepared: Option<order_rules::Prepared>,
) -> GatewayResult<TradeResult> {
    // Решение 398: сроки ожидания итога — до постановки (и у рыночной продажи с готовым ордером): не задана — ордера нет.
    let times = order_state::times(ctx).map_err(|e| crate::venues::own_id::unsent(e, &req))?;
    let ready = prepared.is_some();
    let p = match prepared {
        Some(p) => p,
        None => order_rules::ready(ctx, symbols, &req).map_err(|e| crate::venues::own_id::unsent(e, &req))?,
    };
    crate::venues::own_id::unchanged(&req, p.qty).map_err(|e| ctx.tag(e))?;
    // Нет ответа на постановку — OutcomeUnknown (rest.rs, решение 64): ядро не повторяет. Решение 231: свой ID у каждой
    // постановки свой (решение 114) — ошибка несёт «чем найти» (newClientOrderId), и ядро ищет ордер само
    // (resolve.rs, Query Order details по clientOrderID); сразу здесь не ищем.
    let pending = found(&p, &req);
    // Расчётный круг (gateway/settlement_intent.rs): свой newClientOrderId сохраняется в журнале ДО POST — после потери
    // ответа ордер сверяется по нему (settle.rs). Вне круга — без записи и без запросов.
    crate::gateway::settlement_intent::before_send(&pending).await.map_err(|e| crate::venues::own_id::unsent(e, &req))?;
    let post = Box::pin(rest::signed(
        ctx,
        Method::POST,
        "/openApi/spot/v1/trade/order",
        p.params,
        Op::Trade,
    ));
    let placed = if ready {
        patience::scope(Duration::ZERO, post).await
    } else {
        post.await
    }
    .map_err(|e| crate::venues::own_id::refused(e, &req, super::errors::firm).pending(pending.clone()))?;
    // Решение 231 (Тигран, 08.11): HTTP успешен, а orderId нет — ордер мог быть принят, итог неизвестен (как у MEXC
    // trade.rs, решение 118): не BadResponse (по нему правила шлюза могли бы повторить — второй ордер), а OutcomeUnknown
    // с «чем найти» — ядро выяснит ордер по newClientOrderId (resolve.rs).
    let order_id = num::text_opt(&placed, "orderId").ok_or_else(|| {
        ctx.tag(GatewayError::new(
            ErrorCode::OutcomeUnknown,
            None,
            format!(
                "{}: ордер принят без orderId в ответе — итог неизвестен",
                p.symbol
            ),
        ))
        .with_raw(placed.to_string())
        .pending(pending.clone())
    })?;
    crate::gateway::order_mark::placed(&order_id);
    let by_id = pending.with_ref(&order_id);
    let state = order_state::settle(ctx, &p.symbol, &order_id, times)
        .await
        .map_err(|e| e.pending(by_id.clone()))?;
    let unit = symbols.quote_unit(&p.symbol);
    order_state::result(ctx, req, &state, order_id, unit).map_err(|e| e.pending(by_id))
}

/// «Чем найти» ордер, если исход окажется неизвестен (решение 231). Ошибок нет.
fn found(p: &order_rules::Prepared, req: &TradeRequest) -> PendingRef {
    PendingRef::order(&p.symbol, &p.client_id, p.qty, &req.cash)
}

/// Решение 770: ордер обмена до отправки — те же правила и округление, что у trade; ордера нет. Возвращает: запрос со своим ID для trade и «чем найти» для
/// базы. Ошибки: как у проверки ордера — ордер не ставился.
pub fn prepare(
    ctx: &Ctx,
    symbols: &Symbols,
    req: TradeRequest,
) -> GatewayResult<(TradeRequest, PendingRef)> {
    let p = order_rules::ready(ctx, symbols, &req)?;
    let found = found(&p, &req);
    Ok(crate::venues::own_id::prepared(req, found))
}
