//! Файл: venues/kucoin/withdraw_ready.rs
//! Что делает: контракт withdraw_ready KuCoin — хватает ли монеты для вывода сейчас. Решение 528 (живая BANK
//! 20261215035441874BANK: отказ 115008 «… BANK are currently locked from withdrawal») ввело проверку по квоте;
//! решение 574 (бывш. 529 release-1216) меняет формулу: свободно = main + trade (trade — только при venue.withdraw_from_trade = да, ровно когда
//! адаптер сам переводит trade → main в выводе, fund_move.rs:77). Причина — со слов постановки 15.12 (сырой ответ в
//! репо ещё не записан — docs/TASKS.md 574-а): квота USDT availableAmount 2.63592607 = main, 515.27 на trade в квоту не
//! вошли. availableAmount квоты в решении больше не участвует — только в тексте для сверки.
//! lockedAmount квоты > 0 → «не готово» без вычитания (решение судьи 574): документация не говорит ни счёт, ни
//! единицу lockedAmount, ни связь с holds. holds не вычитаются повторно — берётся поле available счетов.
//! «Готово» = всего на счетах хватает (не «своих»): защита чужих денег — книга в выводе (transfers.rs, решение 577).
//! ТОЛЬКО ЧТЕНИЕ (решение судьи В1 528): ни перевода, ни записи книги — ожидание можно прервать без последствий.
//! Ядро зовёт только при заданной venue.withdraw_ready_wait_ms [kucoin] (withdraw_wait.rs); не задана — без запросов.
//! Порядок: проверка → готово; иначе одно ожидание срока ядра и ещё одна проверка (интервалов опроса нет).
//! «Не готово» вывод не отменяет: отказ 115008 закрывает повтор решения 166 (transfer_locked.rs).
//! Кто вызывает: mod.rs (контракт withdraw_ready).
//! От чего зависит: rest.rs (Pool::Management), account.rs (trade), main_balance.rs (main), num.rs, ctx.rs, errors.rs,
//! core/types (WithdrawReady).
//! Настройки: venue.bsc_network, venue.<сеть>_network [kucoin] — chain квоты по сети монеты (gateway/own_nets.rs); venue.withdraw_from_trade [kucoin] — учитывать ли trade.
//!
//! Официальная документация:
//! • «Get Withdrawal Quotas» GET /api/v1/withdrawals/quotas
//!   https://www.kucoin.com/docs-new/rest/account-info/withdrawals/get-withdrawal-quotas — availableAmount «Current
//!   available withdrawal amount», lockedAmount «Total locked amount (including the amount locked into USDT for each
//!   currency)» (kucoin-universal-sdk spec/rest/api/openapi-account-withdrawal.json);
//! • «Get Account List - Spot» GET /api/v1/accounts https://www.kucoin.com/docs-new/api-3470125 — available «Funds
//!   available to withdraw or trade», holds «Funds on hold (not available for use)», type main / trade
//!   (spec/rest/api/openapi-account-account.json; пул Management, вес 5 — account.rs).

use std::time::Duration;

use reqwest::Method;
use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::{Asset, WithdrawReady};
use crate::gateway::errors::GatewayResult;
use crate::gateway::own_nets;

use super::ctx::Ctx;
use super::errors::Op;
use super::reply::Pool;
use super::{account, main_balance, num, rest};

/// Готовность вывода (шапка). Документация: «Get Withdrawal Quotas», «Get Account List - Spot». Принимает: монету
/// (тикер KuCoin), сумму, срок. Возвращает: WithdrawReady (free — main + trade'). Ошибки: настройка venue.bsc_network,
/// ключ, связь, ответ — любой из трёх ответов не пришёл.
pub async fn wait(
    ctx: &Ctx,
    asset: &Asset,
    amount: Decimal,
    wait: Duration,
) -> GatewayResult<WithdrawReady> {
    let first = once(ctx, asset, amount).await?;
    if first.ready == Some(true) {
        return Ok(first);
    }
    tokio::time::sleep(wait).await;
    once(ctx, asset, amount).await
}

/// Одна проверка: квота, trade, main — параллельно (чтения не атомарны между собой — FMEA решения 574).
/// Документация: как в шапке. Принимает: монету, сумму. Возвращает: WithdrawReady. Ошибки: как wait (частичный ответ
/// не используется).
async fn once(ctx: &Ctx, asset: &Asset, amount: Decimal) -> GatewayResult<WithdrawReady> {
    let ticker = asset.ticker.as_str();
    let from_trade = ctx.flag("venue.withdraw_from_trade").unwrap_or(false);
    let (quota, trade, main) = tokio::try_join!(
        quota(ctx, asset),
        account::balances(ctx, Some(ticker)),
        main_balance::main_available(ctx, ticker),
    )?;
    let trade: Decimal = trade.iter().filter(|b| b.asset == ticker).map(|b| b.free).sum();
    decide(&quota, trade, main, from_trade, amount)
}

/// Квота вывода по монете и ЕЁ сети (решение 760: монета Base спрашивалась по сети BSC; без сети — venue.bsc_network,
/// как раньше). Документация: «Get Withdrawal Quotas». Принимает: монету. Возвращает: data.
/// Ошибки: имя сети монеты у KuCoin не задано, ключ, связь, ответ KuCoin.
async fn quota(ctx: &Ctx, asset: &Asset) -> GatewayResult<Value> {
    let chain = own_nets::name_of(&ctx.settings, ctx.at(), asset.chain.as_ref()).map_err(|e| ctx.tag(e))?;
    let q = vec![("currency", asset.ticker.clone()), ("chain", chain)];
    let path = "/api/v1/withdrawals/quotas";
    rest::signed(ctx, Method::GET, path, q, None, Op::Other, Pool::Management).await
}

/// Решение 574 (чистая функция). Принимает: data квоты (availableAmount, lockedAmount — «Get Withdrawal Quotas»),
/// available trade и main («Get Account List - Spot»), учитывать ли trade (venue.withdraw_from_trade), сумму вывода.
/// Возвращает: free = main + (trade при from_trade), ready = lockedAmount == 0 и free ≥ суммы. Ошибки: BadResponse —
/// нет поля квоты.
pub fn decide(
    quota: &Value,
    trade: Decimal,
    main: Decimal,
    from_trade: bool,
    amount: Decimal,
) -> GatewayResult<WithdrawReady> {
    let avail = num::dec(quota, "availableAmount")?;
    let locked = num::dec(quota, "lockedAmount")?;
    let free = main + if from_trade { trade } else { Decimal::ZERO };
    let trade_txt = if from_trade {
        trade.to_string()
    } else {
        format!("{trade} (не считается — venue.withdraw_from_trade нет)")
    };
    Ok(WithdrawReady {
        ready: Some(locked.is_zero() && free >= amount),
        free: Some(free),
        source: format!(
            "REST KuCoin, всего на счетах: main {main}, trade {trade_txt}; квота availableAmount {avail}, \
             lockedAmount {locked}"
        ),
    })
}
