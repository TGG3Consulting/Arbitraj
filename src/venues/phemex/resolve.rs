//! Файл: venues/phemex/resolve.rs
//! Что делает: решение 619 — выяснение неизвестного исхода у Phemex.
//! - ордер (trade): Query orders по своему clOrdID; запись должна быть одна и наша (gateway/own_op.rs: symbol, side,
//!   baseQtyEv, createTimeNs); окончательная — итог (result), нет — ядро спросит ещё. Отмены нет: ордер бота всегда IOC /
//!   FOK (решение 264). В описании ответа поля clOrdID нет — свой ID сверяет биржа (фильтр запроса), а если поле пришло,
//!   оно тоже обязано совпасть;
//! - вывод (withdraw): своего ID у вывода Phemex нет — transfers::matches: та же монета, сеть, адрес и сумма, подан не
//!   раньше отправки (допуск часов — venue.recv_window_ms); ровно одна свободная запись (own_op::one) — наш вывод, несколько — сразу человек.
//!
//! «Не найден» нигде не значит «не ушёл»: документация этого не обещает. Масштабы монет и монета получения для разбора
//! итога — в PendingRef.parse / received (pending): справочник к моменту вопроса мог обновиться.
//! Кто вызывает: mod.rs (Venue::resolve_trade, resolve_withdraw) — ядро core/outcome_resolve.rs; trade.rs (pending).
//! От чего зависит: order_state.rs, transfers.rs, symbols.rs, num.rs, errors.rs, gateway/{own_op, pending}.rs.
//! Настройки: через history.rs — venue.history_rows; через transfers.rs — venue.recv_window_ms.
//!
//! Официально: https://phemex-docs.github.io/#query-orders-by-order-id-or-client-order-id (GET
//! /api-data/spots/orders/by-order-id: symbol, clOrdID; ответ — symbol, side, baseQtyEv, createTimeNs, ordStatus),
//! #query-withdraw-history-records (transfers.rs). Записанных ответов нет — проверено по документации.

use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::core::types::{TradeRequest, TradeResult, Transfer, WithdrawRequest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::own_op::{self, Seen};
use crate::gateway::pending::{self, PendingRef};

use super::ctx::Ctx;
use super::order_rules::Prepared;
use super::symbols::Symbols;
use super::{errors, history_page, num, order_state, transfers};

/// Масштабы пары для разбора итога (PendingRef.parse).
#[derive(Serialize, Deserialize)]
struct Scales {
    base: u32,
    quote: u32,
}

/// Что делает: «чем найти» ордер. Принимает: подготовленный ордер, время отправки (Unix, с), валюту пары. Ошибок нет.
pub fn pending(p: &Prepared, sent_s: i64, cash: &crate::core::types::Cash) -> PendingRef {
    PendingRef {
        sent_at_s: Some(sent_s),
        parse: serde_json::to_value(Scales { base: p.base_scale, quote: p.quote_scale }).ok(),
        ..PendingRef::order(&p.symbol, &p.cl_ord_id, p.qty, cash).received_coin(&p.received)
    }
}

/// Подготовленный ордер из «чем найти» — для разбора итога (цена и параметры запроса в нём не участвуют). None — полей
/// нет. Ошибок нет.
fn prepared(p: &PendingRef) -> Option<Prepared> {
    let s: Scales = serde_json::from_value(p.parse.clone()?).ok()?;
    Some(Prepared {
        symbol: p.symbol.clone()?,
        qty: p.sent_qty?,
        price: Decimal::ZERO,
        cl_ord_id: p.client_id.clone()?,
        received: p.received.clone()?,
        base_scale: s.base,
        quote_scale: s.quote,
        query: Vec::new(),
    })
}

/// Что делает: окончательный итог ордера. Принимает: окружение, справочник (масштаб монеты комиссии), исходный запрос,
/// «чем найти». Возвращает: Some(итог); None — не найден или ещё не окончательный. Ошибки: «чем найти» неполное
/// (BadResponse); запрос; NotApplicable — запись не наша или их несколько; OutcomeUnknown — комиссия не прочитана.
pub async fn trade(ctx: &Ctx, symbols: &Symbols, req: TradeRequest, p: &PendingRef) -> GatewayResult<Option<TradeResult>> {
    let o = prepared(p).ok_or_else(|| errors::bad("«чем найти» ордер неполное", &format!("{p:?}")))?;
    let rows = order_state::rows(ctx, &o.symbol, &o.cl_ord_id).await?;
    let s = match rows.as_slice() {
        [] => return Ok(None),
        [one] => one,
        many => return Err(own_op::stranger(&ctx.venue(), &format!("{} ордеров с одним clOrdID", many.len()))),
    };
    let created_ns = s.get("createTimeNs").and_then(num::to_int);
    let seen = Seen {
        client: num::text_opt(s, "clOrdID").or_else(|| p.client_id.clone()),
        symbol: num::text_opt(s, "symbol"),
        side: num::text_opt(s, "side"),
        qty: num::scaled_opt(s, "baseQtyEv", o.base_scale)?,
        created_ms: created_ns.and_then(|ns| i64::try_from(ns / 1_000_000).ok()),
    };
    own_op::order(&ctx.venue(), req.side, p, &seen)?;
    if !order_state::is_final(s) {
        return Ok(None);
    }
    order_state::result(ctx, req, s, &o, &symbols.scales()).map(Some)
}

/// Что делает: создан ли вывод (шапка). Принимает: окружение, справочник (масштаб монеты), исходный запрос, «чем найти»
/// (ключ учёта и время отправки). Возвращает: Some(перевод Pending с id Phemex); None — записи пока нет. Ошибки: запрос;
/// NotApplicable — записей несколько или нет времени отправки (исход проверяет человек).
pub async fn withdraw(ctx: &Ctx, symbols: &Symbols, req: WithdrawRequest, p: &PendingRef) -> GatewayResult<Option<Transfer>> {
    let (Some(key), Some(sent)) = (p.client_id.as_deref(), p.sent_at_s) else {
        let m = "вывод Phemex без времени отправки не найти: своего ID у него нет";
        return Err(ctx.tag(GatewayError::new(ErrorCode::NotApplicable, None, m)));
    };
    symbols.ensure_fresh(ctx).await?;
    let ids = transfers::matches(ctx, symbols, &req, (sent, transfers::slack_ms(ctx)?)).await?;
    let one = own_op::one(&ctx.venue(), key, &own_op::terms(&req, req.amount), ids)?;
    // Страница статусов могла быть снята до этой записи — следующий опрос статуса берёт новую.
    history_page::stale(transfers::HIST, "");
    Ok(one.map(|id| pending::created(ctx.venue(), req, id)))
}
