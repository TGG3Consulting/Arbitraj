//! Файл: venues/bsc_dex/quote/exact_out_fit.rs
//! Что делает: решение 509 (п. 3) — точный выход (покупка «с конца», route_calc.rs buy_step) через пул БЕЗ обратной
//! формулы: StableSwap, Solidly stable, DODO PMM, PMM от оракула (WooFi / Metric). Раньше pool_quote::swap отказывал
//! («точный выход не поддерживается») и такой хоп при покупке отпадал всегда. Теперь вход подбирается по ПРЯМОЙ формуле
//! того же пула (pool_quote::swap, точный вход): секущая внутри скобки [мало, достаточно] с шагом деления пополам на
//! каждом третьем шаге и проверкой «вход − 1» у найденной границы; не больше dex.exact_out_fit_max_iters прямых расчётов.
//! Итог — наименьший проверенный вход, на котором прямой расчёт даёт выход ≥ нужного; Swapped — факт прямого расчёта
//! на этом входе (amount_out может быть больше нужного — лишнее остаётся у кошелька, перерасчёта не требуется).
//! Предел итераций исчерпан до доказанного минимума — берётся наименьший найденный достаточный вход (переплата, не
//! недобор); достаточного нет — NoRoute.
//! Задержка: обычные пулы (V2, V3 и все с обратной формулой) идут прямо в pool_quote::swap — одна проверка вида пула
//! (needs_fit, сравнение перечислений) без чтения настроек; подбор — только для перечисленных видов и только там, где
//! расчёт покупки уже идёт (кандидаты пути).
//! Кто вызывает: quote/route_calc.rs (buy_step).
//! От чего зависит: quote/pool_quote.rs (swap), pools/registry.rs (Entry), math/swap_cl.rs (Swapped), ctx.rs.
//! Настройки: dex.exact_out_fit_max_iters [bsc_dex] — не задана или 0: подбора нет, хоп отпадает с причиной (как раньше).

use alloy_primitives::{Address, U256};

use crate::core::types::{PoolKind, PoolState};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::math::swap_cl::Swapped;
use super::super::pools::families::Proto;
use super::super::pools::registry::Entry;
use super::pool_quote;

/// Имя настройки предела прямых расчётов.
pub const NAME: &str = "dex.exact_out_fit_max_iters";

/// Нет ли у пула обратной формулы точного выхода в pool_quote::swap (те же условия, что у его веток отказа).
/// Принимает: запись пула. Возвращает: true — нужен подбор. Ошибок нет.
pub fn needs_fit(e: &Entry) -> bool {
    let v = e.family.variant;
    if v.spectra() {
        return false;
    }
    match (&e.pool.state, e.pool.kind) {
        (PoolState::Pmm(_), PoolKind::Pmm) => true,
        (PoolState::StableSwap(_), PoolKind::StableSwap) => true,
        (PoolState::Solidly { stable, .. }, _) => {
            *stable && e.family.proto != Proto::CamelotV2 && !v.solidly_clone()
        }
        (PoolState::OraclePmm(_), kind) => {
            let ladder = kind == PoolKind::OraclePmm || (kind == PoolKind::Cl && v.launch());
            let other = v.aqua()
                || (kind == PoolKind::Cl && v.basestonk())
                || (kind == PoolKind::OraclePmm && super::uses_wallet_quoter(v));
            ladder && !other
        }
        _ => false,
    }
}

/// Точный выход `want` из пула. Пул с обратной формулой — pool_quote::swap как есть; без неё — подбор входа (см. шапку).
/// Принимает: окружение, пул, токен входа, нужный выход в единицах токена. Возвращает: Swapped. Ошибки: как
/// pool_quote::swap; NoRoute — подбор выключен (настройка) или достаточного входа нет.
pub fn swap_out(ctx: &Ctx, e: &Entry, token_in: Address, want: U256) -> GatewayResult<Swapped> {
    if !needs_fit(e) {
        return pool_quote::swap(ctx, e, token_in, false, want);
    }
    let iters = ctx
        .int(NAME)
        .ok()
        .and_then(|v| usize::try_from(v).ok())
        .unwrap_or(0);
    if iters == 0 {
        // Подбор выключен — прежняя причина пула.
        return pool_quote::swap(ctx, e, token_in, false, want);
    }
    let no = |w: &str| {
        ctx.err(
            ErrorCode::NoRoute,
            format!("{} {}: точный выход подбором: {w}", e.family.title, e.ticker),
        )
    };
    let payout = |x: U256| {
        pool_quote::swap(ctx, e, token_in, true, x)
            .ok()
            .filter(|s| s.complete)
            .map(|s| s.amount_out)
    };
    match fit(want, iters, payout) {
        Some((x, y)) => Ok(Swapped {
            amount_in: x,
            amount_out: y,
            complete: true,
        }),
        None => Err(no(&format!("за {iters} прямых расчётов входа с нужным выходом нет"))),
    }
}

/// Подбор наименьшего входа x с payout(x) ≥ want (payout — монотонная прямая формула; None — обмен невозможен).
/// Принимает: нужный выход, предел вызовов payout, payout. Возвращает: (вход, выход на нём) или None. Ошибок нет.
pub fn fit(want: U256, iters: usize, payout: impl Fn(U256) -> Option<U256>) -> Option<(U256, U256)> {
    if want.is_zero() {
        return None;
    }
    // Скобка: lo — проверенно мало (выход < want или 0), hi — проверенно достаточно; cap — первый вход с отказом выше
    // достаточного (обмен невозможен — например больше запаса).
    let (mut lo, mut ylo) = (U256::ZERO, U256::ZERO);
    let mut hi: Option<(U256, U256)> = None;
    let mut cap: Option<U256> = None;
    let mut x = want;
    for step in 0..iters {
        match payout(x) {
            Some(y) if y >= want => hi = Some((x, y)),
            Some(y) => (lo, ylo) = (x, y),
            // Обмен невозможен (вход больше запаса или иной откат) — верхняя граница поиска.
            None => cap = Some(cap.map_or(x, |c| c.min(x))),
        }
        x = match hi {
            Some((h, _)) => {
                if h - lo <= U256::ONE {
                    return hi;
                }
                let mid = lo + (h - lo) / U256::from(2);
                // Секущая между точками скобки (с округлением вверх), раз в три шага — пополам.
                let sec = if step % 3 == 2 || hi.map(|v| v.1) == Some(ylo) {
                    mid
                } else {
                    let (h, yh) = hi?;
                    let need = want - ylo;
                    let span = yh - ylo;
                    lo + ((h - lo) * need).div_ceil(span)
                };
                // Внутри скобки; секущая попала на h — проверить h − 1 (доказательство минимума).
                sec.clamp(lo + U256::ONE, h - U256::ONE)
            }
            None => match cap {
                Some(c) if c <= lo + U256::ONE => return None,
                Some(c) => lo + (c - lo) / U256::from(2),
                None if ylo.is_zero() => x.saturating_mul(U256::from(1024)),
                // Пропорция от точки ниже нужного, с запасом вверх (секущая от нуля).
                None => (x * want).div_ceil(ylo).max(x + U256::ONE).min(x.saturating_mul(U256::from(16))),
            },
        };
    }
    hi
}
