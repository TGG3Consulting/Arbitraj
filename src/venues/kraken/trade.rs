//! Файл: venues/kraken/trade.rs
//! Что делает: покупка или продажа на Kraken лимитным ордером со сроком IOC / FOK по худшей допустимой цене (что не
//! исполнилось сразу — снимает биржа); затем окончательное состояние и факт (количество, средняя цена, комиссия и её
//! монета — order_state.rs). Правила — order_rules.rs (та же функция у check_order, решение 134).
//! Кто вызывает: mod.rs (trade).
//! Решение 268: тот же путь постановки и итога — у рыночной продажи (market_sell.rs передаёт готовый ордер, prepared).
//! Решение 619: «чем найти» — у каждой ошибки «итог неизвестен»: исход выясняет бот (resolve.rs).
//! От чего зависит: order_rules.rs, order_state.rs, rest.rs, symbols.rs, num.rs, ctx.rs.
//! Настройки: через order_rules.rs и order_state.rs; venue.quote_asset (монета комиссии итога) — здесь, до постановки
//! (решение 398).
//!
//! Официально — POST /0/private/AddOrder (OpenAPI spot-rest.yaml, схема add): result {descr {order}, txid [..]}.
//! Ответ без txid при пустом error — итог неизвестен (повтор дал бы второй ордер).

use serde_json::Value;

use crate::core::types::{TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;

use super::ctx::Ctx;
use super::errors::Op;
use super::symbols::Symbols;
use super::{order_rules, order_state, rest};

/// Ставит ордер и возвращает фактический результат. Ошибки: OrderRejected (правила, отказ Kraken), OutcomeUnknown —
/// ордер мог быть принят, итог не получен (решение 64).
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
    // Решение 398: монета комиссии итога — валюта пары ордера (решение 770), основная — venue.quote_asset — до постановки: не
    // задана — ордера нет (раньше читалась после исполнения, и итог ордера терялся ошибкой «не задана»).
    let quote = ctx.quote_of(&req.cash).map_err(|e| crate::venues::own_id::unsent(e, &req))?;
    let pending = found(&p, &req, &quote);
    let placed = rest::private(ctx, "AddOrder", p.form.clone(), Op::Trade).await;
    let placed = placed.and_then(|res| {
        res.get("txid")
            .and_then(Value::as_array)
            .and_then(|a| a.first())
            .and_then(Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| {
                ctx.tag(GatewayError::new(
                    ErrorCode::OutcomeUnknown,
                    None,
                    format!(
                        "{}: ордер принят без txid в ответе — итог неизвестен",
                        p.symbol
                    ),
                ))
                .with_raw(res.to_string())
            })
    });
    let txid = match placed {
        Ok(id) => id,
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            match order_state::recover(ctx, &p.cl_ord_id).await {
                Some(id) => id,
                None => return Err(e.pending(pending)),
            }
        }
        Err(e) => return Err(crate::venues::own_id::refused(super::errors::exact(e, &req), &req, super::errors::firm).pending(pending)),
    };
    crate::gateway::order_mark::placed(&txid);
    let known = pending.with_ref(&txid);
    let state = match order_state::settle(ctx, &txid).await {
        Ok(s) => s,
        Err(e) => return Err(e.pending(known)),
    };
    order_state::result(ctx, req, &state, txid, quote).map_err(|e| e.pending(known))
}

/// «Чем найти» ордер, если исход окажется неизвестен (решение 231). Ошибок нет.
fn found(p: &order_rules::Prepared, req: &TradeRequest, quote: &str) -> PendingRef {
    PendingRef {
        sent_at_s: Some(chrono::Utc::now().timestamp()),
        parse: Some(serde_json::json!({ "quote": quote })),
        ..PendingRef::order(&p.symbol, &p.cl_ord_id, p.qty, &req.cash)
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
    let quote = ctx.quote_of(&req.cash)?;
    let found = found(&p, &req, &quote);
    Ok(crate::venues::own_id::prepared(req, found))
}
