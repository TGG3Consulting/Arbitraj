//! Файл: venues/bsc_dex/exec/tip_gate.rs
//! Что делает: решение 628 (T628-01) — пул, чья цена хуже при чаевых выше предела (OraclePmmData.tip_limit; LunarBase,
//! pools/lunar/tip.rs), такой сделкой не берётся:
//! - by_price — по цене газа плана: отбор пулов (маршрут строится через другие) и страховка после выбора; здесь же
//!   прежний предел цены газа пар Solidly (решение 273) — одно место «почему этот пул не при этой цене газа»;
//! - sending — по чаевым самой транзакции, когда её цена уже посчитана (ступень выхода, минимум каналов, доля прибыли
//!   чаевыми): выше предела — транзакция не подписывается, nonce не занят.
//!
//! Чаевые транзакции: тип 2 — maxPriorityFeePerGas (платится не больше их); legacy — вся gasPrice: базовая цена блока
//! BSC — 0, а где она не 0, проверка только строже. В плане типа 2 — цена плана минус база: цена плана уже не ниже
//! минимума каналов, а отправка добирает до него именно чаевыми (send/tx_price.rs floored). Предел — из состояния пула в
//! памяти, запросов нет.
//! Кто вызывает: quote/select.rs, exec/solidly_gate.rs (by_price), exec/solidly_direct.rs (least), exec/swap_send.rs
//! (LIMIT), exec/txs.rs (swap), exec/bundle_send.rs (sending). Другому пути отправки прямого модуля — тоже swap, сразу
//! после его цены транзакции.
//! От чего зависит: core/types (PoolState), math/solidly_fee.rs, quote/gas_base.rs, send/{gas_mode, tx_price}.rs.
//! Настройки: своих нет; чаевые плана — dex.gas_mode, send.tip_mode [площадка DEX].

use alloy_primitives::U256;

use crate::core::types::PoolState;
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::math::solidly_fee;
use super::super::pools::registry::Entry;
use super::super::quote::gas_base;
use super::super::send::gas_mode::{self, GasMode};
use super::super::send::tx_price::TxPrice;

tokio::task_local! {
    /// Предел чаевых пула обмена, который сейчас отправляет прямой модуль.
    pub(super) static LIMIT: Option<u64>;
}

/// Предел чаевых пула; None — цена от чаевых не зависит. Ошибок нет.
fn limit(e: &Entry) -> Option<u64> {
    match &e.pool.state {
        PoolState::OraclePmm(d) => d.tip_limit,
        _ => None,
    }
}

/// Наименьший предел чаевых пулов; None — пределов нет. Ошибок нет.
pub fn least<'a>(entries: impl IntoIterator<Item = &'a Entry>) -> Option<u64> {
    entries.into_iter().filter_map(limit).min()
}

/// Причина словами: чаевые выше предела. None — не выше. Ошибок нет.
fn over(tip: U256, limit: u64) -> Option<String> {
    (tip > U256::from(limit)).then(|| {
        format!("чаевые сделки {tip} wei выше предела пула {limit} wei — выше него пул платит меньше котировки")
    })
}

/// Чаевые, с которыми уйдёт транзакция плана (см. шапку). Принимает: окружение, цену газа плана и базовую цену блока, wei.
/// Ошибки: NotConfigured (dex.gas_mode, send.tip_mode); StaleData — базовой цены блока в памяти нет.
pub fn planned(ctx: &Ctx, price: U256, base: Option<U256>) -> GatewayResult<U256> {
    if gas_mode::read(ctx)? == GasMode::Legacy {
        return Ok(price);
    }
    let base = base.ok_or_else(|| ctx.err(ErrorCode::StaleData, "нет базовой цены блока — чаевые сделки неизвестны"))?;
    Ok(price.saturating_sub(base).max(U256::from(gas_base::tip_wei(ctx)?)))
}

/// Почему пул не берётся при этой цене газа плана: предел чаевых (см. шапку) или предел цены газа пары Solidly.
/// Принимает: окружение, базовую цену блока (спрашивается, только если у пула есть предел), пул, цену газа плана, wei.
/// Возвращает: причину или None. Ошибок нет: чаевые плана неизвестны — это и есть причина.
pub fn by_price(ctx: &Ctx, base: impl FnOnce() -> Option<U256>, e: &Entry, price: U256) -> Option<String> {
    if let PoolState::Solidly { gate, .. } = &e.pool.state {
        return solidly_fee::blocked(gate, Some(price));
    }
    let limit = limit(e)?;
    match planned(ctx, price, base()) {
        Ok(tip) => over(tip, limit),
        Err(e) => Some(e.message),
    }
}

/// Перед подписью: чаевые самой транзакции не выше предела пулов. Принимает: окружение, цену транзакции, предел (None —
/// предела нет). Ошибки: NoRoute — выше предела (транзакция не подписана и не отправлена).
pub fn sending(ctx: &Ctx, price: &TxPrice, limit: Option<u64>) -> GatewayResult<()> {
    let tip = match price {
        TxPrice::Legacy(p) => *p,
        TxPrice::Eip1559(f, _) => U256::from(f.tip),
    };
    match limit.and_then(|l| over(tip, l)) {
        Some(why) => Err(ctx.err(ErrorCode::NoRoute, format!("{why}; обмен не отправлен"))),
        None => Ok(()),
    }
}

/// То же для обмена прямым модулем (предел — LIMIT; вне него проверки нет). Ошибки: как sending.
pub(in crate::venues::bsc_dex) fn swap(ctx: &Ctx, price: &TxPrice) -> GatewayResult<()> {
    sending(ctx, price, LIMIT.try_with(|l| *l).ok().flatten())
}
