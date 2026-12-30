//! Файл: venues/kraken/resolve.rs
//! Что делает: решение 619 — выяснение неизвестного исхода у Kraken.
//! - ордер (trade): поиск по своему cl_ord_id среди открытых и закрытых (order_state::by_own_id, без отмены), сверка «это
//!   наш ордер» (gateway/own_op.rs: cl_ord_id, пара и сторона из descr, vol, opentm), затем обычное доведение (settle —
//!   только если он ещё не окончательный) и итог (result; монета комиссии — из «чем найти»);
//! - вывод (withdraw): своего ID у вывода нет — withdraw_search::matches по реквизитам отправки; ровно одна свободная
//!   запись (own_op::one) — наш вывод, несколько — сразу человек.
//!
//! «Не найден» нигде не значит «не ушёл»: документация этого не обещает.
//! Кто вызывает: mod.rs (Venue::resolve_trade, resolve_withdraw) — ядро core/outcome_resolve.rs, core/manual_own/late_ask.rs.
//! От чего зависит: order_state.rs, withdraw_search.rs, symbols.rs, num.rs, errors.rs, gateway/{own_op, pending}.rs.
//! Настройки: venue.funding_list_limit [kraken]; через order_state.rs — venue.order_poll_ms, venue.order_final_wait_ms.
//!
//! Официально: https://docs.kraken.com/api/docs/rest-api/get-closed-orders и .../get-open-orders — фильтр cl_ord_id; ордер:
//! cl_ord_id, vol, opentm («Unix timestamp of when order was placed»), status, descr {pair, type}. Пара в descr — короткое
//! имя (в примере XBTGBP), а ключ AssetPairs бывает длинным: принимается ключ или wsname без «/». Записанных ответов нет —
//! проверено по документации.

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;

use crate::core::types::{TradeRequest, TradeResult, Transfer, WithdrawRequest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::own_op::{self, Seen};
use crate::gateway::pending::{self, PendingRef};

use super::ctx::Ctx;
use super::symbols::Symbols;
use super::withdraw_search::{self, Sent};
use super::{errors, num, order_state};

/// Что делает: окончательный итог ордера. Принимает: окружение, справочник (имена пары), исходный запрос, «чем найти».
/// Возвращает: Some(итог); None — не найден. Ошибки: «чем найти» неполное (BadResponse); запрос; NotApplicable — запись не
/// наша; OutcomeUnknown — итог не получен.
pub async fn trade(ctx: &Ctx, symbols: &Symbols, req: TradeRequest, p: &PendingRef) -> GatewayResult<Option<TradeResult>> {
    let quote = p.parse.as_ref().and_then(|v| num::text_opt(v, "quote"));
    let (Some(symbol), Some(client), Some(quote)) = (p.symbol.as_deref(), p.client_id.as_deref(), quote) else {
        return Err(errors::bad("«чем найти» ордер неполное", &format!("{p:?}")));
    };
    let Some((id, mut s)) = order_state::by_own_id(ctx, client).await? else {
        return Ok(None);
    };
    // Решение 770: имя — по паре самого ордера: его валюта могла уйти из набора ядра.
    let short = symbols
        .wsname(symbol)
        .ok_or_else(|| errors::bad("пары ордера нет в справочнике AssetPairs", symbol))?
        .replace('/', "");
    let pair = num::text_opt(&s["descr"], "pair");
    let seen = Seen {
        client: num::text_opt(&s, "cl_ord_id"),
        symbol: if pair.as_ref() == Some(&short) { Some(symbol.to_string()) } else { pair },
        side: num::text_opt(&s["descr"], "type"),
        qty: num::dec_opt(&s, "vol")?,
        created_ms: num::dec_opt(&s, "opentm")?.and_then(|t| (t * Decimal::ONE_THOUSAND).to_i64()),
    };
    own_op::order(&ctx.venue(), req.side, p, &seen)?;
    if !order_state::is_final(&s) {
        s = order_state::settle(ctx, &id).await?;
    }
    order_state::result(ctx, req, &s, id, quote).map(Some)
}

/// Что делает: создан ли вывод (шапка). Принимает: окружение, исходный запрос, «чем найти» (ключ учёта, время отправки,
/// реквизиты Sent). Возвращает: Some(перевод Pending с withdrawal_id); None — записи пока нет. Ошибки: запрос;
/// NotApplicable — записей несколько или реквизитов нет (исход проверяет человек).
pub async fn withdraw(ctx: &Ctx, req: WithdrawRequest, p: &PendingRef) -> GatewayResult<Option<Transfer>> {
    let sent = p.parse.clone().and_then(|v| serde_json::from_value::<Sent>(v).ok());
    let (Some(key), Some(at), Some(x)) = (p.client_id.as_deref(), p.sent_at_s, sent) else {
        let m = "вывод Kraken без реквизитов отправки не найти: своего ID у него нет";
        return Err(ctx.tag(GatewayError::new(ErrorCode::NotApplicable, None, m)));
    };
    let limit = ctx.int("venue.funding_list_limit")?;
    let ids = withdraw_search::matches(ctx, limit, &x, at).await?;
    let one = own_op::one(&ctx.venue(), key, &own_op::terms(&req, x.amount), ids)?;
    Ok(one.map(|id| pending::created(ctx.venue(), req, id)))
}
