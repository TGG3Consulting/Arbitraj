//! Файл: venues/kucoin/withdraw_ready.rs
//! Что делает: решение 528 (живая BANK 20261215035441874BANK: перегон KuCoin → Gate отказан 115008 «… 69426.00633504
//! BANK are currently locked from withdrawal») — контракт withdraw_ready KuCoin: доступна ли монета для вывода сейчас
//! по квоте вывода. ТОЛЬКО ЧТЕНИЕ (решение судьи В1): ни перевода trade → main, ни других действий — ожидание можно
//! прервать без последствий. Ядро зовёт только при заданной venue.withdraw_ready_wait_ms [kucoin] (withdraw_wait.rs);
//! не задана — как раньше, без запроса.
//! Порядок: квота → availableAmount ≥ суммы — готово; иначе одно ожидание срока ядра и ещё одна квота (интервалов
//! опроса нет). «Не готово» вывод не отменяет: отказ 115008 закрывает повтор решения 166 (transfer_locked.rs).
//! Смысл availableAmount (счёт main или trade + main) в документации не описан — включать настройку для KuCoin только
//! после записи живого ответа (docs/TASKS.md, 528-2а).
//! Кто вызывает: mod.rs (контракт withdraw_ready).
//! От чего зависит: rest.rs (Pool::Management), num.rs, ctx.rs, errors.rs, core/types (WithdrawReady).
//! Настройки: venue.bsc_network [kucoin] — chain запроса.
//!
//! Официальная документация: «Get Withdrawal Quotas» GET /api/v1/withdrawals/quotas
//! https://www.kucoin.com/docs-new/rest/account-info/withdrawals/get-withdrawal-quotas — availableAmount «Current
//! available withdrawal amount», lockedAmount «Total locked amount (including the amount locked into USDT for each
//! currency)» (поля — как в withdraw_quota.rs).

use std::time::Duration;

use reqwest::Method;
use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::{Asset, WithdrawReady};
use crate::gateway::errors::GatewayResult;

use super::ctx::Ctx;
use super::errors::Op;
use super::reply::Pool;
use super::{num, rest};

/// Готовность вывода (шапка). Документация: «Get Withdrawal Quotas». Принимает: монету (тикер KuCoin), сумму, срок.
/// Возвращает: WithdrawReady (free — availableAmount). Ошибки: настройка venue.bsc_network, ключ, связь, ответ.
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

/// Один запрос квоты. Документация: «Get Withdrawal Quotas». Принимает: монету, сумму. Возвращает: WithdrawReady.
/// Ошибки: как wait.
async fn once(ctx: &Ctx, ticker: &str, amount: Decimal) -> GatewayResult<WithdrawReady> {
    let chain = ctx.text("venue.bsc_network")?;
    let q = vec![("currency", ticker.to_string()), ("chain", chain)];
    let path = "/api/v1/withdrawals/quotas";
    let data = rest::signed(ctx, Method::GET, path, q, None, Op::Other, Pool::Management).await?;
    parse(&data, amount)
}

/// Разбор data квоты. Документация: «Get Withdrawal Quotas», поля availableAmount, lockedAmount. Принимает: data,
/// сумму вывода. Возвращает: ready = availableAmount ≥ суммы, free = availableAmount. Ошибки: BadResponse — нет поля.
pub fn parse(data: &Value, amount: Decimal) -> GatewayResult<WithdrawReady> {
    let free = num::dec(data, "availableAmount")?;
    let locked = num::dec(data, "lockedAmount")?;
    Ok(WithdrawReady {
        ready: Some(free >= amount),
        free: Some(free),
        source: format!("REST квота вывода KuCoin: availableAmount {free}, lockedAmount {locked}"),
    })
}
