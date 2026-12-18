//! Файл: venues/okx/withdraw_ready.rs
//! Что делает: решение 528 — контракт withdraw_ready OKX: доступна ли монета для вывода сейчас. ТОЛЬКО ЧТЕНИЕ (без
//! перевода trading → funding — его делает сам вывод, transfers.rs → fund_move::to_funding). Ядро зовёт только при
//! заданной venue.withdraw_ready_wait_ms [okx] (core/withdraw_wait.rs); не задана — как раньше, без запроса.
//! Вывод OKX идёт с funding, недостающее переводится с trading (transfers.rs), поэтому доступно к выводу =
//! свободно на funding (fund_lookup::funding_free, availBal) + maxWd (сколько можно перевести с trading на funding).
//! Готово — сразу; нет — одно ожидание срока ядра и ещё одна проверка (интервалов опроса нет). «Не готово» вывод не
//! отменяет. Живых ответов max-withdrawal не записано — docs/TASKS.md 528-2д.
//! Кто вызывает: mod.rs (контракт withdraw_ready).
//! От чего зависит: rest.rs, num.rs, fund_lookup.rs, ctx.rs, errors.rs, core/types (WithdrawReady).
//! Настройки: нет.
//!
//! Официальная документация: «Get maximum withdrawals» GET /api/v5/account/max-withdrawal
//! https://www.okx.com/docs-v5/en/#trading-account-rest-api-get-maximum-withdrawals — «Retrieve the maximum
//! transferable amount from trading account to funding account»; ccy; ответ data[]: ccy, maxWd «Maximum withdrawal
//! (excluding borrowed assets under Spot mode/Multi-currency margin/Portfolio margin)», maxWdEx, spotOffsetMaxWd…;
//! «Get balance» GET /api/v5/asset/balances (availBal) — fund_lookup.rs.

use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::{Asset, WithdrawReady};
use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::num;

/// Готовность вывода (шапка). Документация: «Get maximum withdrawals», «Get balance». Принимает: монету (тикер OKX),
/// сумму, срок. Возвращает: WithdrawReady (free — funding + maxWd). Ошибки: ключ, связь, ответ.
pub async fn wait(
    ctx: &Ctx,
    asset: &Asset,
    amount: Decimal,
    wait: Duration,
) -> GatewayResult<WithdrawReady> {
    let first = once(ctx, &asset.ticker, amount).await?;
    if first.ready == Some(true) {
        return Ok(first);
    }
    tokio::time::sleep(wait).await;
    once(ctx, &asset.ticker, amount).await
}

/// Одна проверка: funding + maxWd. Документация: как wait. Принимает: монету, сумму. Ошибки: как wait.
async fn once(ctx: &Ctx, ticker: &str, amount: Decimal) -> GatewayResult<WithdrawReady> {
    let funding = super::fund_lookup::funding_free(ctx, ticker).await?;
    let q = vec![("ccy", ticker.to_string())];
    let data = super::rest::get(ctx, "/api/v5/account/max-withdrawal", q).await?;
    let max = parse(&data, ticker)?;
    let free = funding + max;
    Ok(WithdrawReady {
        ready: Some(free >= amount),
        free: Some(free),
        source: format!("REST OKX: funding availBal {funding} + maxWd {max}"),
    })
}

/// Разбор data max-withdrawal. Документация: «Get maximum withdrawals», поля ccy, maxWd. Принимает: data (массив),
/// монету. Возвращает: maxWd монеты (строки нет — 0). Ошибки: BadResponse — не массив, maxWd не число.
pub fn parse(data: &Value, ticker: &str) -> GatewayResult<Decimal> {
    let list = data
        .as_array()
        .ok_or_else(|| super::errors::bad("max-withdrawal не массив", &data.to_string()))?;
    let mut sum = Decimal::ZERO;
    for r in list
        .iter()
        .filter(|r| num::text_opt(r, "ccy").as_deref() == Some(ticker))
    {
        sum += num::dec(r, "maxWd")?;
    }
    Ok(sum)
}
