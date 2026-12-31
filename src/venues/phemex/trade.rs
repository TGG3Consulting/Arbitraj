//! Файл: venues/phemex/trade.rs
//! Что делает: покупка или продажа на Phemex лимитным ордером с худшей допустимой ценой и сроком ImmediateOrCancel /
//! FillOrKill (что не исполнилось сразу — снимает биржа); затем окончательное состояние и факт (количество, сумма,
//! комиссия и её монета — order_state.rs). Правила — order_rules.rs (та же функция у check_order, решение 134).
//! Кто вызывает: mod.rs (trade).
//! Решение 268: тот же путь постановки и итога — у рыночной продажи (market_sell.rs передаёт готовый ордер, prepared).
//! Решение 619: «чем найти» — у каждой ошибки «итог неизвестен»: исход выясняет бот (resolve.rs).
//! От чего зависит: order_rules.rs, order_state.rs, rest.rs, symbols.rs, ctx.rs.
//! Настройки: через order_rules.rs и order_state.rs.
//!
//! Официально — Place order (HTTP PUT, prefered) PUT /spot/orders/create?… (https://phemex-docs.github.io/
//! #place-order-http-put-prefered). Группа лимита: в таблицах групп (#api-groups) пути PUT /spot/orders/create нет; по
//! правилу «APIs which is not in contract or spotOrder group is categorized into other group» он в others; фактическая
//! группа — по заголовкам ответа (журнал venue.rate_headers, решение 562). Ответ data — ордер со статусом «Created» и
//! bizError; это приём ордера, не исполнение (итог — Query orders by client order ID). HTTP 5XX — «execution status is
//! UNKNOWN» (General API information): ордер ищется по своему clOrdID до venue.order_final_wait_ms (order_state::settle;
//! отмены нет — IOC/FOK отменить нельзя, коды 11109/11110, решение 264); не найден — «итог неизвестен» (решение 64).
//! Повтора постановки нет.
//! Решение 264 — ответ постановки читается: bizError (пример ответа — 0; ненулевой — код таблицы BizError,
//! https://phemex-docs.github.io/#error-codes) и ordStatus «Rejected» (Common order fields) — отказ сразу, без опроса.
//! cumBaseQtyEv, cumQuoteQtyEv, avgPriceEp, cumFeeEv ответа итогом не берутся: описания полей ответа в офдоке нет, а
//! ordStatus примера — «Created» (не окончательный, в перечне Order status его нет); итог — Query orders by client
//! order ID. Сырой ответ пишется на диск (rest.rs) — сверка на живом ордере.

use reqwest::Method;
use serde_json::Value;

use crate::core::types::{TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::errors::Op;
use super::symbols::Symbols;
use super::{errors, num, order_rules, order_state, rest};

/// Ставит ордер и возвращает фактический результат. Ошибки: OrderRejected (правила, отказ Phemex),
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
    let pending = super::resolve::pending(&p, chrono::Utc::now().timestamp(), &req.cash);
    let path = "/spot/orders/create";
    let placed = rest::signed(ctx, Method::PUT, path, p.query.clone(), None, Op::Trade).await;
    let mut told = false;
    match placed {
        // Решение 770: отказ в bizError — тем же правилом, что отказ в code ниже.
        Ok(d) => {
            if let Err(e) = accepted(&d) {
                return Err(crate::venues::own_id::refused(e, &req, errors::firm).pending(pending));
            }
            if let Some(id) = num::text_opt(&d, "orderID") {
                crate::gateway::order_mark::placed(&id);
                told = true;
            }
        }
        // Ордер мог быть принят — ищем по своему clOrdID (settle); не найден — OutcomeUnknown оттуда же.
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            let m = format!(
                "{}: {} — ищем ордер по clOrdID {}",
                p.symbol, e.message, p.cl_ord_id
            );
            ctx.log(Level::Warn, "venue.trade", m).await;
        }
        Err(e) => return Err(crate::venues::own_id::refused(e, &req, errors::firm).pending(pending)),
    }
    let state = match order_state::settle(ctx, &p).await {
        Ok(s) => {
            // Решение 770: ответ на постановку потерян, ордер найден по clOrdID — номер ядру отсюда.
            if let Some(id) = num::text_opt(&s, "orderID").filter(|_| !told) {
                crate::gateway::order_mark::placed(&id);
            }
            s
        }
        Err(e) => return Err(e.pending(pending)),
    };
    order_state::result(ctx, req, &state, &p, &symbols.scales()).map_err(|e| e.pending(pending))
}

/// Что делает: проверка ответа постановки (решение 264): bizError не 0 — отказ по таблице BizError (errors::from_code:
/// «не хватает средств» — InsufficientBalance, иначе OrderRejected); ordStatus «Rejected» — OrderRejected.
/// Принимает: data ответа постановки. Ошибки: перечисленные отказы. Поля нет — не отказ (итог — опросом).
pub fn accepted(data: &Value) -> Result<(), GatewayError> {
    let biz = num::text_opt(data, "bizError").unwrap_or_else(|| "0".to_string());
    let status = num::text_opt(data, "ordStatus").unwrap_or_default();
    if biz == "0" && status != "Rejected" {
        return Ok(());
    }
    let msg = format!("ордер не принят: bizError {biz}, ordStatus {status}");
    Err(errors::from_code(
        200,
        &biz,
        &msg,
        Op::Trade,
        &data.to_string(),
    ))
}

/// Решение 770: ордер обмена до отправки — те же правила и округление, что у trade; ордера нет. Возвращает: запрос со своим ID для trade и «чем найти» для
/// базы. Ошибки: как у проверки ордера — ордер не ставился.
pub async fn prepare(
    ctx: &Ctx,
    symbols: &Symbols,
    req: TradeRequest,
) -> GatewayResult<(TradeRequest, crate::gateway::pending::PendingRef)> {
    let p = order_rules::ready(ctx, symbols, &req).await?;
    let found = super::resolve::pending(&p, chrono::Utc::now().timestamp(), &req.cash);
    Ok(crate::venues::own_id::prepared(req, found))
}
