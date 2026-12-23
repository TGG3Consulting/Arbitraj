//! Файл: venues/bsc_dex/quote/after_pool.rs
//! Что делает: решение 594 — один обмен маршрута по памяти (Step) и его выход S(x) после крючка; ключ и состояние пула
//! после прошлых обменов, остаётся ли комиссия в кривой, текст отказа «после чужих не исполним».
//! Кто вызывает: quote/after.rs (Step), quote/after_book.rs.
//! От чего зависит: quote/pool_quote.rs, quote/route_calc.rs (keep), quote/select.rs (Usable), pools/registry.rs, num.rs,
//! gateway/quote_ahead.rs (EDGE, SHORT).
//! Настройки: через pool_quote — dex.v2_fee_pct [вид пула V2].

use std::sync::Arc;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::{PoolKind, PoolRef, PoolState};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::quote_ahead::{EDGE, SHORT};

use super::super::ctx::Ctx;
use super::super::num;
use super::super::pools::registry::Entry;
use super::pool_quote;
use super::route_calc::keep;
use super::select::Usable;

/// Пул и направление обмена: (физический пул, вход, выход).
pub type Pair = (PoolRef, Address, Address);

/// Один обмен маршрута по памяти.
pub struct Step {
    pub entry: Arc<Entry>,
    pub token_in: Address,
    pub token_out: Address,
    pub dec_in: u8,
    pub dec_out: u8,
    /// Допуск пула (влияние крючка); None — пул сейчас не допущен, крючок не учитывается.
    pub usable: Option<Usable>,
}

impl Step {
    /// Физический пул и направление. Ошибок нет.
    pub fn pair(&self) -> Pair {
        (self.entry.liquidity_site(), self.token_in, self.token_out)
    }
}

/// Ключ состояния: у пула хранилища — физический пул (одно состояние на все пары), у прочих — сама ссылка. Ошибок нет.
pub fn key(e: &Entry) -> PoolRef {
    if e.pool.kind == PoolKind::VaultPool {
        e.liquidity_site()
    } else {
        e.pool.reference.clone()
    }
}

/// Запись пула с состоянием после обменов; у пула хранилища — со своими индексами пары (graph_seq.rs). Ошибок нет.
pub fn moved(e: &Entry, st: &PoolState) -> Entry {
    let mut state = st.clone();
    if let (PoolState::VaultPool(mine), PoolState::VaultPool(next)) = (&e.pool.state, &mut state) {
        (next.i0, next.i1) = (mine.i0, mine.i1);
    }
    let mut out = e.clone();
    out.pool.state = state;
    out
}

/// Остаётся ли комиссия обмена в кривой пула (шапка): следующий обмен видит резерв входа больше, чем S(p). Ошибок нет.
pub fn fee_stays(e: &Entry) -> bool {
    matches!(
        e.pool.state,
        PoolState::UniswapV1(_)
            | PoolState::BancorLegacy(_)
            | PoolState::BancorV3(_)
            | PoolState::BalancerV1(_)
            | PoolState::VaultPool(_)
    )
}

/// S(x): выход пула на вход x после крючка. Ошибки: NoRoute — не исполним целиком.
pub fn out(ctx: &Ctx, s: &Step, e: &Entry, x: U256) -> GatewayResult<U256> {
    let r = pool_quote::swap(ctx, e, s.token_in, true, x).map_err(|w| short(ctx, e, &w.message))?;
    if !r.complete {
        return Err(short(ctx, e, "обмен не исполним целиком"));
    }
    after_hook(ctx, s, x, r.amount_out)
}

/// Выход после влияния крючка на входе x; вне измеренного — наибольшее влияние лесенки. Ошибки: NoRoute (число).
pub fn after_hook(ctx: &Ctx, s: &Step, x: U256, got: U256) -> GatewayResult<U256> {
    let pct = s.usable.as_ref().map_or(Decimal::ZERO, |u| {
        u.hook.pct_at(u.hook_pct, x).unwrap_or(u.hook_pct)
    });
    if pct.is_zero() {
        return Ok(got);
    }
    num::to_decimal(got, s.dec_out)
        .and_then(|v| num::to_units((v * keep(pct)).max(Decimal::ZERO), s.dec_out))
        .ok_or_else(|| ctx.err(ErrorCode::NoRoute, "выход вне диапазона чисел"))
}

/// Отказ «не исполним после чужих»: у пула с картой тиков или бинов — край карты, у прочих — ликвидность. Ошибок нет.
pub fn short(ctx: &Ctx, e: &Entry, why: &str) -> GatewayError {
    let what = if e.ticks.is_some() || e.bins.is_some() { EDGE } else { SHORT };
    ctx.err(
        ErrorCode::NoRoute,
        format!("{what}: {} {} — {why}", e.family.title, e.ticker),
    )
}
