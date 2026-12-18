//! Файл: venues/bybit/withdraw_ready.rs
//! Что делает: решение 528 — контракт withdraw_ready Bybit: доступна ли монета для вывода сейчас — сумма
//! withdrawableAmount счетов вывода (venue.withdraw_account, те же счета, что у вывода transfers.rs: accountType).
//! ТОЛЬКО ЧТЕНИЕ. Ядро зовёт только при заданной venue.withdraw_ready_wait_ms [bybit] (core/withdraw_wait.rs); не задана
//! — как раньше, без запроса. Готово — сразу; нет — одно ожидание срока ядра и ещё одна проверка (интервалов опроса
//! нет). «Не готово» вывод не отменяет: отказ 131085 закрывает повтор решения 166. Живых ответов не записано —
//! docs/TASKS.md 528-2д.
//! Кто вызывает: mod.rs (контракт withdraw_ready).
//! От чего зависит: rest.rs, num.rs, ctx.rs, errors.rs, core/types (WithdrawReady).
//! Настройки: venue.withdraw_account [bybit].
//!
//! Официальная документация: «Get Withdrawable Amount» GET /v5/asset/withdraw/withdrawable-amount
//! https://bybit-exchange.github.io/docs/v5/asset/balance/delay-amount — coin*; result.withdrawableAmount {SPOT, FUND,
//! UTA, EARN}: у счёта coin, withdrawableAmount «Amount that can be withdrawn», availableBalance (как withdrawable.rs).

use std::time::Duration;

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::{Asset, WithdrawReady};
use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::errors::{self, Op};
use super::{num, rest};

/// Готовность вывода (шапка). Документация: «Get Withdrawable Amount». Принимает: монету (тикер Bybit), сумму, срок.
/// Возвращает: WithdrawReady. Ошибки: venue.withdraw_account не задана, ключ, связь, ответ.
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

/// Один запрос. Документация: «Get Withdrawable Amount». Принимает: монету, сумму. Ошибки: как wait.
async fn once(ctx: &Ctx, ticker: &str, amount: Decimal) -> GatewayResult<WithdrawReady> {
    let accounts = ctx.text("venue.withdraw_account")?;
    let p = vec![("coin", ticker.to_string())];
    let data = rest::get(ctx, "/v5/asset/withdraw/withdrawable-amount", p, Op::Other).await?;
    parse(&data, &accounts, amount)
}

/// Разбор result. Документация: «Get Withdrawable Amount». Принимает: result, счета вывода через запятую, сумму.
/// Возвращает: ready = Σ withdrawableAmount счетов вывода ≥ суммы (счёта нет в ответе — 0). Ошибки: BadResponse —
/// нет withdrawableAmount, у счёта не число.
pub fn parse(data: &Value, accounts: &str, amount: Decimal) -> GatewayResult<WithdrawReady> {
    let wallets = data
        .get("withdrawableAmount")
        .and_then(Value::as_object)
        .ok_or_else(|| errors::bad("нет withdrawableAmount", &data.to_string()))?;
    let mut free = Decimal::ZERO;
    let mut parts = vec![];
    for name in accounts.split(',').map(str::trim).filter(|a| !a.is_empty()) {
        if let Some(w) = wallets.get(name) {
            let can = num::dec(w, "withdrawableAmount")?;
            parts.push(format!("{name} {can}"));
            free += can;
        }
    }
    Ok(WithdrawReady {
        ready: Some(free >= amount),
        free: Some(free),
        source: format!("REST Bybit withdrawableAmount: {}", parts.join(", ")),
    })
}
