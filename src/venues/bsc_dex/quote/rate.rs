//! Файл: venues/bsc_dex/quote/rate.rs
//! Что делает: пересчёт сумм между USDT и встречным токеном пула (промежуточной монетой, решение 52) по живому
//! состоянию лучшего достоверного пула «промежуточная — USDT» реестра — локальной математикой пула (та же, что
//! у котировки). Нужен там, где сумма задана в USDT, а пул — с промежуточной монетой: сумма пробы
//! (check.probe_usdt) и ликвидность пула против dex.min_pool_liquidity_usd.
//! Кто вызывает: check/taxes.rs, check/hooks_probe.rs, check/quoter_cycle.rs, quote/select.rs; best_in — quote/route_gas.rs,
//! pools/ladder_counter.rs (решение 306: суммы лесенки цен пула во встречном токене).
//! От чего зависит: pools/registry.rs, quote/pool_quote.rs, ctx.rs.
//! Настройки: через pool_quote — dex.v2_fee_pct [вид пула V2].

use std::borrow::Borrow;

use alloy_primitives::{Address, U256};

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::pools::registry::{Entry, Registry};
use super::pool_quote;

/// Сколько единиц встречного токена `quote` дают `amount` единиц USDT (точный вход, лучший пул quote–USDT).
/// quote = USDT — та же сумма. Ошибки: NoRoute — нет достоверного пула «quote — USDT», расчёт невозможен.
pub fn from_usdt(
    ctx: &Ctx,
    reg: &Registry,
    usdt: Address,
    quote: Address,
    amount: U256,
) -> GatewayResult<U256> {
    best(ctx, reg, usdt, quote, usdt, amount)
}

/// Сколько единиц USDT дают `amount` единиц встречного токена `quote` (точный вход, лучший пул quote–USDT).
/// quote = USDT — та же сумма. Ошибки: NoRoute — нет достоверного пула «quote — USDT», расчёт невозможен.
pub fn to_usdt(
    ctx: &Ctx,
    reg: &Registry,
    usdt: Address,
    quote: Address,
    amount: U256,
) -> GatewayResult<U256> {
    best(ctx, reg, usdt, quote, quote, amount)
}

/// Наибольший выход по пулам «quote — USDT» на точный вход token_in. Ошибки: NoRoute.
fn best(
    ctx: &Ctx,
    reg: &Registry,
    usdt: Address,
    quote: Address,
    token_in: Address,
    amount: U256,
) -> GatewayResult<U256> {
    observed(ctx, reg, usdt, quote, token_in, amount, |_| ()).map(|r| r.0)
}

/// Amount and oldest observation on the rate's winning path. Cash itself needs no pool.
pub fn to_usdt_observed(
    ctx: &Ctx,
    reg: &Registry,
    cash: Address,
    token: Address,
    amount: U256,
) -> GatewayResult<(U256, Option<chrono::DateTime<chrono::Utc>>)> {
    observed(ctx, reg, cash, token, token, amount, |e| e.pool.received_at)
}

/// For a multi-hop rate carry the oldest observation on its winning path.
/// Existing amount-only callers use a zero-sized witness.
fn observed<W: Ord + Copy>(
    ctx: &Ctx,
    reg: &Registry,
    cash: Address,
    quote: Address,
    token_in: Address,
    amount: U256,
    witness: impl Fn(&Entry) -> W + Copy,
) -> GatewayResult<(U256, Option<W>)> {
    if quote == cash {
        return Ok((amount, None));
    }
    let direct = best_with(
        ctx,
        &reg.pair_arcs(quote, cash),
        quote,
        token_in,
        amount,
        witness,
    );
    let Some(w) = wrapped_bridge(ctx, cash, quote) else {
        return direct.map(|(v, t)| (v, Some(t)));
    };
    let target = if token_in == quote { cash } else { quote };
    let bridge = best_with(
        ctx,
        &bridge_pools(reg, token_in, w),
        w,
        token_in,
        amount,
        witness,
    )
    .and_then(|(mid, first)| {
        let (out, second) = best_with(ctx, &bridge_pools(reg, w, target), target, w, mid, witness)?;
        Ok((out, first.min(second)))
    });
    match (direct, bridge) {
        (Ok(a), Ok(b)) => Ok(a.max(b)),
        (Err(_), Ok(b)) => Ok(b),
        (a, _) => a,
    }
    .map(|(v, t)| (v, Some(t)))
}

/// Две разрешённые промежуточные валюты и отдельное разрешение искать их общую пару.
pub(crate) fn wrapped_bridge(ctx: &Ctx, usdt: Address, quote: Address) -> Option<Address> {
    let (w, allowed) = bridge_settings(ctx)?;
    (w != quote && w != usdt && quote != usdt && allowed.contains(&quote)).then_some(w)
}
pub(crate) fn bridge_settings(ctx: &Ctx) -> Option<(Address, Vec<Address>)> {
    if !ctx.flag("dex.intermediate_wrapped_bridge").unwrap_or(false)
        || !ctx.flag("dex.intermediate_enabled").unwrap_or(false)
        || ctx.text("dex.router_mode").ok().as_deref() != Some("graph")
        || ctx.int("dex.route_max_hops").ok()? < 3
    {
        return None;
    }
    let w = ctx.addr("dex.native_wrapped").ok()?;
    let allowed = ctx
        .settings
        .addresses("dex.intermediate_tokens", ctx.at())
        .ok()?;
    allowed.contains(&w).then_some((w, allowed))
}
pub(crate) fn bridge_pools(reg: &Registry, a: Address, b: Address) -> Vec<std::sync::Arc<Entry>> {
    let mut pairs = reg.pair_arcs(a, b);
    pairs.extend(reg.pair_arcs(b, a));
    pairs
}

/// То же по уже взятым пулам «quote — USDT» (решение 129: учёт газа в графе берёт их один раз на котировку, а не на
/// каждый путь); в расчёт идут только достоверные и НЕспящие пулы (решение арбитра 29.11.2026). Принимает: пулы пары (копии записей или `Arc` записей реестра — решение 410, t195), встречный токен (для
/// текста), токен входа, сумму. Ошибки: NoRoute.
pub fn best_in<E: Borrow<Entry>>(
    ctx: &Ctx,
    pools: &[E],
    quote: Address,
    token_in: Address,
    amount: U256,
) -> GatewayResult<U256> {
    best_with(ctx, pools, quote, token_in, amount, |_| ()).map(|r| r.0)
}

fn best_with<E: Borrow<Entry>, W: Ord>(
    ctx: &Ctx,
    pools: &[E],
    quote: Address,
    token_in: Address,
    amount: U256,
    witness: impl Fn(&Entry) -> W,
) -> GatewayResult<(U256, W)> {
    pools
        .iter()
        .map(<E as Borrow<Entry>>::borrow)
        // Решение арбитра 29.11.2026 (ветка settle-base-feed): спящий (мелкий) пул слушается только по добавлению
        // ликвидности (pools/depth.rs) — обмены его состояние не обновляют; курс по нему — по устаревшим данным
        // («не торгуем вслепую»). Раньше часть вызывающих (ladder_counter.rs, bin_depth.rs) отсеивала спящие сама,
        // остальные (газ пути, глубина в USD, налоги, проба) — нет. Теперь — общим правилом для всех.
        .filter(|e| e.valid && !e.asleep)
        .filter_map(|e| {
            let s = pool_quote::swap(ctx, e, token_in, true, amount).ok()?;
            s.complete.then(|| (s.amount_out, witness(e)))
        })
        .max()
        .ok_or_else(|| no_route(ctx, quote))
}

/// Отказ «нет курса» best_in (и памяти курса quote/rate_memo.rs) — одна причина на оба места. Принимает: окружение,
/// встречный токен. Возвращает: ошибку NoRoute. Ошибок нет.
pub fn no_route(ctx: &Ctx, quote: Address) -> crate::gateway::errors::GatewayError {
    ctx.err(
        ErrorCode::NoRoute,
        format!(
            "нет достоверного неспящего пула {quote} — {} для пересчёта суммы (спящий — мелкий пул: его обмены не \
             слушаются, состояние устарело; или ни один пул не принял сумму целиком)",
            super::super::place_label::quote(ctx)
        ),
    )
}
