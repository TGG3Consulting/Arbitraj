//! Файл: venues/kucoin/order_rules.rs
//! Что делает: правила ордера KuCoin — ОДНА функция для настоящего ордера (trade.rs) и для проверки без исполнения
//! (mod.rs → check_order, решение 134): пара торгуется, срок действия снимает неисполненное (IOC/FOK), количество и цена
//! после округления до шагов, минимум и максимум количества, минимальная сумма, сроки ожидания итога (ready). Пробный
//! ордер POST /api/v1/hf/orders/test с тем же телом (venue.order_test_first, probe) — ТОЛЬКО в проверке без исполнения
//! (check); перед настоящей покупкой и продажей его нет (решение 412).
//! Кто вызывает: trade.rs (ready — перед постановкой), mod.rs (check_order → check — предпроверка ядра перед покупкой),
//! тесты.
//! От чего зависит: symbols.rs (правила пары), rest.rs (пробный ордер), order_state.rs (сроки), ctx.rs.
//! Настройки: venue.order_time_in_force [kucoin] (IOC или FOK), venue.order_test_first [kucoin]; через order_state.rs —
//! venue.order_poll_ms, venue.order_final_wait_ms (без них ордер не ставится: после постановки — поздно).
//!
//! Официально:
//! - Add Order (HF) https://www.kucoin.com/docs-new/api-3470188 и Add Order Sync https://www.kucoin.com/docs-new/api-3470170
//!   — clientOid («can only contain numbers, letters, underscores (_), and hyphens (-)… The maximum length for the
//!   ClientOid is 40 characters», «Please do not initiate requests using the same clientOid»), side buy/sell, symbol,
//!   type limit, price («must be a multiple of priceIncrement»), size («a positive-integer multiple of baseIncrement and
//!   must be between baseMinSize and baseMaxSize»), timeInForce GTC/GTT/IOC/FOK.
//! - Add Order Test https://www.kucoin.com/docs-new/api-3470187 — «the request parameters and return parameters of this
//!   endpoint are exactly the same as the order endpoint… the order will not enter the matching system».
//! - Защита цены priceLimitRate (GET /api/v2/symbols; Add Order → Price Protection): лимитный ордер, чьё исполнение отклонилось
//!   бы сверх порога, снимается ЦЕЛИКОМ. Решение 662: цена ПРОДАЖИ поднимается до порога (protect, protected). Покупку и
//!   проверку без исполнения порог не меняет — отказ даст биржа или пробный ордер.

use reqwest::Method;
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::{Value, json};

use crate::core::types::{Side, TradeRequest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::venues::market_cap::Top;

use super::ctx::Ctx;
use super::errors::Op;
use super::reply::Pool;
use super::symbols::{SymbolRules, Symbols};
use super::{order_state, rest};

/// Предел длины clientOid — официально «The maximum length for the ClientOid is 40 characters».
const MAX_CLIENT_OID: usize = 40;
/// Сроки действия, при которых неисполненное снимает биржа (правило Тиграна): IOC и FOK из перечня timeInForce.
const TIF_ALLOWED: [&str; 2] = ["IOC", "FOK"];

/// Ордер, прошедший правила: что уйдёт на биржу.
#[derive(Debug, Clone)]
pub struct Prepared {
    pub symbol: String,
    pub qty: Decimal,
    pub price: Decimal,
    pub client_oid: String,
    /// Тело запроса (то же уходит в пробный ордер проверки без исполнения — probe).
    pub body: Value,
}

/// Что делает: правила пары без сети — торгуется ли, срок действия, округление, пределы.
/// Принимает: правила пары, сторону, количество, худшую цену, срок действия (venue.order_time_in_force).
/// Возвращает: (количество, цена) после округления. Ошибки: текст причины (ордер не будет принят).
pub fn check_rules(
    rules: &SymbolRules,
    side: Side,
    qty: Decimal,
    worst: Decimal,
    tif: &str,
) -> Result<(Decimal, Decimal), String> {
    let s = &rules.symbol;
    if !rules.tradable() {
        return Err(format!(
            "{s}: пара не торгуется (enableTrading или аукцион открытия), статус {}",
            rules.status
        ));
    }
    if !TIF_ALLOWED.contains(&tif) {
        return Err(format!(
            "{s}: venue.order_time_in_force = {tif} — нужен IOC или FOK (неисполненное снимает биржа)"
        ));
    }
    let qty = round(qty, rules.step_size, RoundingStrategy::ToZero);
    let how = if side == Side::Buy {
        RoundingStrategy::ToZero
    } else {
        RoundingStrategy::AwayFromZero
    };
    let price = round(worst, rules.tick_size, how);
    if qty <= Decimal::ZERO || price <= Decimal::ZERO {
        return Err(format!(
            "{s}: после округления количество {qty} или цена {price} не больше нуля"
        ));
    }
    if let Some(min) = rules.min_qty
        && qty < min
    {
        return Err(format!("{s}: количество {qty} меньше baseMinSize {min}"));
    }
    if let Some(max) = rules.max_qty
        && qty > max
    {
        return Err(format!("{s}: количество {qty} больше baseMaxSize {max}"));
    }
    let notional = qty * price;
    if let Some(min) = rules.min_notional
        && notional < min
    {
        return Err(format!("{s}: сумма {notional} меньше minFunds {min}"));
    }
    Ok((qty, price))
}

/// Что делает: всё, что проходит ордер до постановки — правила пары, сроки ожидания. Вызывают И настоящий ордер
/// (trade.rs), И проверка без исполнения (check). Пробного ордера здесь нет (решение 412).
/// Принимает: окружение, справочник пар (свежесть — у вызывающего), запрос. Возвращает: Prepared.
/// Ошибки: OrderRejected (правила), NotConfigured (настройки), BadResponse (пары нет).
pub async fn ready(ctx: &Ctx, symbols: &Symbols, req: &TradeRequest) -> GatewayResult<Prepared> {
    let rules = symbols.rules(ctx, &req.asset.ticker, &req.cash)?;
    let tif = ctx.text("venue.order_time_in_force")?;
    let (qty, price) = check_rules(&rules, req.side, req.qty, req.worst_price.get(), &tif)
        .map_err(|m| reject(ctx, m))?;
    order_state::times(ctx)?;
    let buy = req.side == Side::Buy;
    let client_oid = crate::venues::own_id::of(req, || client_oid(buy, &req.deal_id));
    let body = json!({
        "clientOid": client_oid,
        "side": if buy { "buy" } else { "sell" },
        "symbol": rules.symbol,
        "type": "limit",
        "price": price.normalize().to_string(),
        "size": qty.normalize().to_string(),
        "timeInForce": tif,
    });
    Ok(Prepared {
        symbol: rules.symbol,
        qty,
        price,
        client_oid,
        body,
    })
}

/// Что делает: решение 662 — цена лимитной продажи не глубже порога защиты: лучший покупатель × (1 − rate). Официально — Add
/// Order, Price Protection (https://www.kucoin.com/docs-new/rest/spot-trading/orders/add-order): пример дан для покупки, зеркальную
/// формулу продажи утвердил владелец 13.12.2026 (sell_band.rs). Принимает: priceLimitRate пары, лучшего покупателя, худшую
/// цену. Возвращает: большую из цены и порога; порог неизвестен, нет покупателя или граница не больше нуля — цену. Ошибок нет.
pub fn protect(rate: Option<Decimal>, best: Option<Decimal>, worst: Decimal) -> Decimal {
    rate.zip(best)
        .map(|(rate, best)| best * (Decimal::ONE - rate))
        .filter(|floor| *floor > Decimal::ZERO)
        .map_or(worst, |floor| floor.max(worst))
}

/// Что делает: решение 662 — ордер продажи с ценой, поднятой до порога защиты (protect). Принимает: окружение, справочник пар,
/// запрос, лучшие цены из памяти. Возвращает: (ордер, строка для журнала); None — покупка или цена не глубже порога: ордер
/// собирает trade.rs, как раньше. Ошибки: как у ready.
pub async fn protected(
    ctx: &Ctx,
    symbols: &Symbols,
    req: &TradeRequest,
    top: Top,
) -> GatewayResult<Option<(Prepared, String)>> {
    if req.side != Side::Sell {
        return Ok(None);
    }
    let rate = symbols.rules(ctx, &req.asset.ticker, &req.cash)?.price_limit_rate;
    let worst = protect(rate, top.bid, req.worst_price.get());
    if worst <= req.worst_price.get() {
        return Ok(None);
    }
    let raised = TradeRequest {
        worst_price: crate::core::types::OwnPx::new(worst),
        ..req.clone()
    };
    let p = ready(ctx, symbols, &raised).await?;
    let show = |v: Option<Decimal>| v.map_or("?".to_string(), |v| v.normalize().to_string());
    let note = format!(
        "{}: цена лимитной продажи поднята до порога защиты KuCoin: было {}, стало {} (лучший покупатель {}, priceLimitRate {}) — \
         глубже порога биржа снимает ордер целиком (решение 662)",
        p.symbol,
        req.worst_price.get().normalize(),
        p.price.normalize(),
        show(top.bid),
        show(rate)
    );
    Ok(Some((p, note)))
}

/// Что делает: проверка ордера без исполнения (контракт check_order, решение 134 — предпроверка продажи на бирже B до
/// покупки): правила (ready) и пробный ордер (probe), если включён. Ошибки: как у ready и probe.
pub async fn check(ctx: &Ctx, symbols: &Symbols, req: &TradeRequest) -> GatewayResult<()> {
    let p = ready(ctx, symbols, req).await?;
    probe(ctx, &p).await
}

/// Что делает: пробный ордер с телом готового ордера, если venue.order_test_first = да (не задана — нет).
/// Решение 412 (Тигран 19.11): только в проверке без исполнения (check), не перед настоящим ордером.
/// Ошибки: OrderRejected (отказ пробного), прочие коды сбоя — как есть.
/// Официально: Add Order Test https://www.kucoin.com/docs-new/api-3470187.
pub async fn probe(ctx: &Ctx, p: &Prepared) -> GatewayResult<()> {
    if ctx.flag("venue.order_test_first").unwrap_or(false) {
        test(ctx, &p.symbol, p.body.clone()).await?;
    }
    Ok(())
}

/// Пробный ордер: проверка параметров без исполнения. Код ошибки сохраняется (RateLimited, Unreachable и др.);
/// непонятный ответ — OrderRejected.
async fn test(ctx: &Ctx, symbol: &str, body: Value) -> GatewayResult<()> {
    let path = "/api/v1/hf/orders/test";
    rest::signed(
        ctx,
        Method::POST,
        path,
        vec![],
        Some(body),
        Op::Other,
        Pool::Spot,
    )
    .await
    .map(|_| ())
    .map_err(|e| {
        let code = match e.code {
            ErrorCode::BadResponse => ErrorCode::OrderRejected,
            c => c,
        };
        let message = format!("{symbol}: пробный ордер отклонён — {}", e.message);
        ctx.tag(GatewayError { code, message, ..e })
    })
}

/// Свой ID ордера (решение 114): новый у каждой попытки — метка (мс, 9 цифр) в начале, номер сделки — для поиска.
/// Возвращает: буквы, цифры, «_», «-», не длиннее 40. Ошибок нет.
pub fn client_oid(buy: bool, deal_id: &str) -> String {
    let attempt = chrono::Utc::now()
        .timestamp_millis()
        .rem_euclid(1_000_000_000);
    format!("{}{attempt:09}_{deal_id}", if buy { "b" } else { "s" })
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
        .take(MAX_CLIENT_OID)
        .collect()
}

/// Округление до шага (шаг 0 — без округления). Ошибок нет.
pub fn round(v: Decimal, step: Decimal, how: RoundingStrategy) -> Decimal {
    if step.is_zero() {
        return v;
    }
    ((v / step).round_dp_with_strategy(0, how) * step).normalize()
}

/// Ошибка «ордер не принят» до отправки.
fn reject(ctx: &Ctx, msg: String) -> GatewayError {
    ctx.tag(GatewayError::new(ErrorCode::OrderRejected, None, msg))
}
