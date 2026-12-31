//! Файл: venues/okx/trade.rs
//! Что делает: покупка или продажа на OKX лимитным ордером типа ioc / fok с худшей допустимой ценой (что не исполнилось
//! сразу — снимает биржа); затем окончательное состояние и факт (количество, средняя цена, комиссия и её монета —
//! order_result.rs). Итог неизвестен — с «чем найти» (PendingRef, решение 231; позднее выяснение — resolve.rs).
//! Правила — order_rules.rs (та же функция у check_order, решение 134).
//! Кто вызывает: mod.rs (trade).
//! Решение 268: тот же путь постановки и итога — у рыночной продажи (market_sell.rs передаёт готовый ордер, prepared).
//! От чего зависит: order_rules.rs, order_state.rs, order_result.rs, gateway/pending.rs, rest.rs, symbols.rs, num.rs,
//! ctx.rs.
//! Настройки: через order_rules.rs и order_state.rs.
//!
//! Официально — «POST / Place order» POST /api/v5/trade/order https://www.okx.com/docs-v5/en/: ответ data[] — ordId,
//! clOrdId, sCode («The code of the event execution result, 0 means success»), sMsg. Ответ без ordId при успешном коде
//! — итог неизвестен (повтор дал бы второй ордер).

use crate::core::types::{TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;

use super::ctx::Ctx;
use super::errors::Op;
use super::symbols::Symbols;
use super::{num, order_result, order_rules, order_state, rest};

/// Ставит ордер и возвращает фактический результат. Ошибки: OrderRejected (правила, отказ OKX — sCode/sMsg),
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
    // Решение 231 (264): «чем найти» — к любому «итог неизвестен» ниже (ядро выяснит исход само, resolve.rs).
    let pending = found(&p, &req);
    let placed = rest::post(ctx, "/api/v5/trade/order", p.body, Op::Trade).await;
    let placed = placed.and_then(|d| {
        let row = rest::first(&d, "trade/order").ok();
        let s_code = row.and_then(|r| num::text_opt(r, "sCode"));
        if let Some(c) = s_code.filter(|c| c != "0") {
            let m = row
                .and_then(|r| num::text_opt(r, "sMsg"))
                .unwrap_or_default();
            return Err(super::errors::from_code(&c, &m, Op::Trade, &d.to_string()));
        }
        row.and_then(|r| num::text_opt(r, "ordId")).ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::OutcomeUnknown,
                None,
                format!(
                    "{}: ордер принят без ordId в ответе — итог неизвестен",
                    p.symbol
                ),
            ))
            .with_raw(d.to_string())
        })
    });
    let order_id = match placed {
        Ok(id) => id,
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            match order_state::recover(ctx, &p.symbol, &p.cl_ord_id).await {
                Some(id) => id,
                None => return Err(e.pending(pending)),
            }
        }
        Err(e) => return Err(crate::venues::own_id::refused(super::errors::exact(e, &req), &req, super::errors::firm).pending(pending)),
    };
    crate::gateway::order_mark::placed(&order_id);
    let out = match order_state::settle(ctx, &p.symbol, &order_id).await {
        Ok(state) => order_result::result(ctx, req, &state, order_id.clone()),
        Err(e) => Err(e),
    };
    out.map_err(|e| e.pending(pending.with_ref(&order_id)))
}

/// «Чем найти» ордер, если исход окажется неизвестен (решение 231). Ошибок нет.
fn found(p: &order_rules::Prepared, req: &TradeRequest) -> PendingRef {
    PendingRef::order(&p.symbol, &p.cl_ord_id, p.qty, &req.cash)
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
