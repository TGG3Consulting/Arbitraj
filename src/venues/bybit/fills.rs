//! Файл: venues/bybit/fills.rs
//! Что делает: комиссия исполненного ордера Bybit и в какой монете (урок 7, 11): (1) cumFeeDetail окончательной записи
//! ордера («Cumulative trading fee details instead of cumExecFee» у спота) — если там ровно одна монета; (2) иначе —
//! исполнения ордера (поток execution.spot или GET /v5/execution/list) со сверкой суммы execQty с cumExecQty ордера
//! (как решение 118, А-🔴1 у MEXC); не сошлось за venue.order_final_wait_ms — OutcomeUnknown, а не заниженная комиссия.
//! Решение 770 (критик П8.1, О4): количество сошлось, а монету комиссии поток не назвал — сразу один запрос REST; не названа и там — факт с
//! пустым тикером: ядро пометит «комиссия не учтена» (core/fills.rs), сделка идёт дальше, купленная монета не лежит непроданной.
//! Кто вызывает: trade.rs (commission), order_rules.rs (limit — проверка до отправки ордера).
//! От чего зависит: rest.rs, num.rs, ctx.rs, private_cache.rs, errors.rs.
//! Настройки: venue.my_trades_limit [bybit] (1..100), venue.order_poll_ms, venue.order_final_wait_ms.
//!
//! Официальная документация:
//! - «Get Open & Closed Orders» https://bybit-exchange.github.io/docs/v5/order/open-order — cumFeeDetail (json,
//!   пример {"MNT": "0.00242968"}).
//! - «Get Trade History» GET /v5/execution/list https://bybit-exchange.github.io/docs/v5/order/execution — category,
//!   orderId, limit («[1, 100]. Default: 50»); list[]: orderId, execId, execQty, execFee, feeCurrency («Trading fee
//!   currency»); «You may have multiple executions in a single order».
//! - Монета комиссии спота — enum «Spot Fee Currency Instruction» (покупка — базовая, продажа — котируемая при
//!   положительной ставке) — берётся по факту из ответа, не выводится.

use std::collections::HashMap;
use std::time::Instant;

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::Fee;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::ctx::Ctx;
use super::errors::Op;
use super::{num, rest};

/// Наибольший limit у /v5/execution/list — из официальной документации («[1, 100]»).
pub const MAX_EXEC_LIMIT: u64 = 100;

/// Читает и проверяет venue.my_trades_limit [bybit]. Ошибки: NotConfigured — не задана или вне 1..=100.
pub fn limit(ctx: &Ctx) -> GatewayResult<u64> {
    let n = ctx.int("venue.my_trades_limit")?;
    if n == 0 || n > MAX_EXEC_LIMIT {
        return Err(ctx.tag(GatewayError::not_set(
            None,
            "venue.my_trades_limit",
            format!("venue.my_trades_limit = {n}: у Bybit /v5/execution/list limit от 1 до {MAX_EXEC_LIMIT}"),
        )));
    }
    Ok(n)
}

/// Что делает: комиссия ордера. Принимает: окружение, orderId, исполнено (cumExecQty), окончательную запись ордера.
/// Возвращает: комиссию по монетам — названную и, если есть, без названия (пустой тикер). Ошибки: BadResponse — комиссия в разных
/// монетах; OutcomeUnknown — исполнения не сошлись с количеством.
pub async fn commission(
    ctx: &Ctx,
    order_id: &str,
    executed: Decimal,
    order: &Value,
) -> GatewayResult<Vec<Fee>> {
    if let Some(detail) = order.get("cumFeeDetail").and_then(Value::as_object)
        && detail.len() == 1
        && let Some((coin, v)) = detail.iter().next()
        && let Some(fee) = num::to_dec(v)
    {
        return Ok(Fee::single(fee, coin.clone()));
    }
    let poll = std::time::Duration::from_millis(ctx.int("venue.order_poll_ms")?);
    let wait = std::time::Duration::from_millis(ctx.int("venue.order_final_wait_ms")?);
    let started = Instant::now();
    let why = loop {
        let stream = ctx.private.fills(order_id);
        let streamed = !stream.is_empty();
        let list = if streamed { Ok(stream) } else { read(ctx, order_id).await };
        let mut got = list.and_then(|l| sum(&l));
        // Поток сошёлся по количеству, но монету не назвал: ждать нечего — её может знать REST. Не узнал — остаётся факт потока.
        if streamed
            && matches!(&got, Ok((qty, fees)) if *qty == executed && fees.contains_key(""))
            && let Ok(full) = read(ctx, order_id).await.and_then(|l| sum(&l))
            && full.0 == executed
        {
            got = Ok(full);
        }
        let why = match got {
            Ok((_, fees)) if fees.keys().filter(|c| !c.is_empty()).count() > 1 => {
                let coins: Vec<&String> = fees.keys().collect();
                return Err(super::errors::bad(
                    &format!("ордер {order_id}: комиссия в разных монетах {coins:?}"),
                    "",
                ));
            }
            Ok((qty, fees)) if qty == executed => {
                // Названная — первой.
                let (named, unnamed): (Vec<_>, Vec<_>) = fees.into_iter().partition(|(coin, _)| !coin.is_empty());
                return Ok(named.into_iter().chain(unnamed).flat_map(|(coin, fee)| Fee::single(fee, coin)).collect());
            }
            Ok((qty, _)) => format!("сумма execQty {qty} не равна cumExecQty {executed}"),
            Err(e) => format!("исполнения не прочитаны: {}", e.message),
        };
        if started.elapsed() >= wait {
            break why;
        }
        ctx.private.wait(poll).await;
    };
    Err(ctx.tag(GatewayError::new(
        ErrorCode::OutcomeUnknown,
        None,
        format!("Ордер {order_id} исполнен на {executed}, но комиссия не подтверждена за venue.order_final_wait_ms: {why}"),
    )))
}

/// Сумма execQty и комиссии по монетам; ненулевой execFee без feeCurrency — под пустым именем: молча его терять нельзя (решение 770).
/// Ошибки: BadResponse — поле не число.
fn sum(list: &[Value]) -> GatewayResult<(Decimal, HashMap<String, Decimal>)> {
    let mut qty = Decimal::ZERO;
    let mut fees: HashMap<String, Decimal> = HashMap::new();
    for t in list {
        qty += num::dec(t, "execQty")?;
        let fee = num::dec_opt(t, "execFee")?.unwrap_or_default();
        match num::text_opt(t, "feeCurrency") {
            Some(c) => *fees.entry(c).or_default() += fee,
            None if fee.is_zero() => {}
            None => *fees.entry(String::new()).or_default() += fee,
        }
    }
    Ok((qty, fees))
}

/// Исполнения ордера по REST. Ошибки: настройка limit, связь, коды Bybit, формат.
async fn read(ctx: &Ctx, order_id: &str) -> GatewayResult<Vec<Value>> {
    let p = vec![
        ("category", "spot".to_string()),
        ("orderId", order_id.to_string()),
        ("limit", limit(ctx)?.to_string()),
    ];
    let d = rest::get(ctx, "/v5/execution/list", p, Op::Other).await?;
    Ok(num::arr(&d, "list")?
        .iter()
        .filter(|t| num::text_opt(t, "orderId").as_deref() == Some(order_id))
        .cloned()
        .collect())
}
