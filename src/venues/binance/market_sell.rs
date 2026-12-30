//! Файл: venues/binance/market_sell.rs
//! Что делает: решение 268 (Тигран 14.11.2026) — РЫНОЧНАЯ ПРОДАЖА на Binance (контракт trade_market_sell): ордер type =
//! MARKET на количество базовой монеты, ответ FULL — как у лимитного. Ядро зовёт только после отказа лимитного ордера
//! продажи «цена вне диапазона» (PriceOutOfRange), когда по свежему стакану продажа выгодна (core/sell_range.rs).
//! Правила пары — те же, что у лимитного ордера (order_rules::check_rules: статус и права, округление количества до
//! шага LOT_SIZE, пределы; сумма NOTIONAL оценивается по худшей цене запроса — в ордер цена не идёт; флаги
//! applyMinToMarket / applyMaxToMarket / applyToMarket = нет — предел суммы не проверяется). Решение 662: количество — не
//! больше MARKET_LOT_SIZE maxQty и кратно его stepSize (venues/market_cap.rs); меньше его minQty — решает биржа. Пара без
//! MARKET в orderTypes — отказ биржи как есть. Постановка и итог — тем же кодом, что у лимитного (trade::trade → order_state.rs: исполнено —
//! по executedQty и cummulativeQuoteQty, цена запроса не участвует). Пробный ордер не делается. Ошибка рыночного ордера
//! никогда не несёт PriceOutOfRange; истечение без исполнения по правилу PRICE_RANGE — OrderNotFilled с причиной
//! (решение 662, trade.rs range_cut): правило действует и на рыночный ордер.
//! Кто вызывает: mod.rs (trade_market_sell из контракта).
//! От чего зависит: order_rules.rs, trade.rs (trade), order_state.rs, fills.rs, symbols.rs, ctx.rs.
//! Настройки: venue.order_time_in_force (только для общих правил пары), ожидание итога — order_state.rs,
//! venue.my_trades_limit — fills.rs.
//!
//! Официальная документация: POST /api/v3/order (rest-api «Trading endpoints», ссылка — order_rules.rs) — параметры по
//! постановке решения 268 (из этой страницы): type = MARKET, quantity — количество базовой монеты, newOrderRespType
//! FULL, как у лимитного; price и timeInForce не передаются.

use rust_decimal::Decimal;

use crate::core::types::{Side, TradeRequest, TradeResult};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::venues::market_cap::{self, Top};

use super::ctx::{Ctx, ID};
use super::order_rules::{self, Prepared};
use super::order_state;
use super::symbols::{SymbolRules, Symbols};

/// Что делает: параметры POST /api/v3/order рыночной продажи. Принимает: символ, количество базовой монеты (после
/// округления), свой ID ордера. Возвращает: параметры запроса. Ошибок нет.
pub fn params(symbol: &str, qty: Decimal, client_id: &str) -> Vec<(&'static str, String)> {
    vec![
        ("symbol", symbol.to_string()),
        ("side", "SELL".to_string()),
        ("type", "MARKET".to_string()),
        ("quantity", qty.normalize().to_string()),
        ("newClientOrderId", client_id.to_string()),
        ("newOrderRespType", "FULL".to_string()),
    ]
}

/// Что делает: рыночный ордер продажи после правил пары (без сети). Принимает: окружение, справочник пар (свежесть — у
/// вызывающего), запрос, лучшие цены из памяти (решение 662). Возвращает: Prepared (qty — не больше рыночного предела; price — худшая цена запроса после округления, только для оценки суммы).
/// Ошибки: NotApplicable (не продажа), OrderRejected (правила), NotConfigured, BadResponse (пары нет).
pub fn ready(
    ctx: &Ctx,
    symbols: &Symbols,
    req: &TradeRequest,
    top: Top,
) -> GatewayResult<Prepared> {
    if req.side != Side::Sell {
        let m = "рыночным ордером — только продажа (решение 268)";
        return Err(ctx.tag(GatewayError::new(ErrorCode::NotApplicable, None, m)));
    }
    let mut rules = symbols.rules(ctx, &req.asset.ticker, &req.cash)?;
    // Решение 662: предел суммы с флагом «к MARKET не применяется» (filters.md NOTIONAL, MIN_NOTIONAL) не проверяется.
    if !rules.min_to_market {
        rules.min_notional = None;
    }
    if !rules.max_to_market {
        rules.max_notional = None;
    }
    let tif = ctx.text("venue.order_time_in_force")?;
    let (qty, price) =
        order_rules::check_rules(&rules, req.side, req.qty, req.worst_price.get(), &tif)
            .map_err(|m| ctx.tag(GatewayError::new(ErrorCode::OrderRejected, None, m)))?;
    // Решение 662: не больше рыночного предела биржи (MARKET_LOT_SIZE.maxQty); минимумы у меньшего количества — по лучшему покупателю.
    let est = top.bid.unwrap_or(req.worst_price.get());
    let ok = |q| order_rules::check_rules(&rules, req.side, q, est, &tif).is_ok();
    let qty = market_cap::cut(qty, Some(rules.market_qty(qty)), rules.step_size, ok);
    order_state::times(ctx)?;
    super::fills::limit(ctx)?;
    let client_id = order_rules::client_id(false, &req.deal_id);
    let params = params(&rules.symbol, qty, &client_id);
    Ok(Prepared {
        symbol: rules.symbol,
        qty,
        price,
        client_id,
        params,
    })
}

/// Что делает: решение 662 — какое правило MARKET_LOT_SIZE уменьшило ордер (для журнала). Принимает: правила пары, количество
/// запроса. Возвращает: (имя, значение) — maxQty, если количество больше него, иначе stepSize. Ошибок нет.
pub fn market_rule(r: &SymbolRules, qty: Decimal) -> (&'static str, Option<Decimal>) {
    match r.market_max_qty.filter(|m| *m < qty) {
        Some(m) => ("MARKET_LOT_SIZE.maxQty", Some(m)),
        None => ("MARKET_LOT_SIZE.stepSize", r.market_step),
    }
}

/// Что делает: рыночная продажа — правила, постановка и итог тем же кодом, что у лимитного ордера (trade::trade с готовым ордером).
/// Принимает: окружение, справочник пар, запрос (сторона Sell), лучшие цены из памяти. Возвращает: факт. Ошибки: как у trade, но без
/// PriceOutOfRange (заменяется на OrderRejected); NotApplicable — не продажа.
pub async fn sell(
    ctx: &Ctx,
    symbols: &Symbols,
    req: TradeRequest,
    top: Top,
) -> GatewayResult<TradeResult> {
    let p = ready(ctx, symbols, &req, top)?;
    let note = symbols.rules(ctx, &req.asset.ticker, &req.cash).ok().and_then(|r| {
        let (rule, limit) = market_rule(&r, req.qty);
        market_cap::note(&p.symbol, (req.qty, p.qty), r.step_size, rule, limit)
    });
    let r = super::trade::trade(ctx, symbols, req, Some(p))
        .await
        .map_err(GatewayError::no_price_range);
    market_cap::log(&ctx.journal, ID, note).await;
    r
}
