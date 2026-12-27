//! Файл: venues/bsc_dex/quote/exact_out_fit.rs
//! Что делает: решение 509 (п. 3) — точный выход (покупка «с конца», route_calc.rs buy_step) через пул БЕЗ обратной
//! формулы: StableSwap, Solidly stable, DODO PMM, PMM от оракула (WooFi / Metric). Раньше pool_quote::swap отказывал
//! («точный выход не поддерживается») и такой хоп при покупке отпадал всегда. Решение 620 (К9): и SmarDex, crypto-пулы
//! Curve (кроме Spectra — у них свой путь), Liquidity Book, Basin, Fluid DEX T1, Shell, Ekubo. Теперь вход подбирается по ПРЯМОЙ формуле
//! того же пула (pool_quote::swap, точный вход): секущая до окрестности ответа, затем «галоп» до скобки [мало, достаточно]
//! и деление пополам до соседних входов; не больше dex.exact_out_fit_max_iters прямых расчётов.
//! Решение 620: старт не зависит от decimals пары (обмен больше запаса пула — шаг вниз в 1024 раза, а не пополам), а
//! подбор кончается, когда вход известен точнее 1/1024 цены одной единицы выхода, — расчётов меньше.
//! Итог — наименьший проверенный вход, на котором прямой расчёт даёт выход ≥ нужного; Swapped — факт прямого расчёта
//! на этом входе (amount_out может быть больше нужного — лишнее остаётся у кошелька, перерасчёта не требуется).
//! Предел итераций исчерпан до доказанного минимума — берётся наименьший найденный достаточный вход (переплата, не
//! недобор); достаточного нет — NoRoute.
//! Задержка: обычные пулы (V2, V3 и все с обратной формулой) идут прямо в pool_quote::swap — одна проверка вида пула
//! (needs_fit, сравнение перечислений) без чтения настроек; подбор — только для перечисленных видов и только там, где
//! расчёт покупки уже идёт (кандидаты пути).
//! Кто вызывает: quote/route_calc.rs (buy_step), quote/direct.rs (покупка в одном пуле с расчётной монетой, решение 689),
//! quote/after_book.rs (прошлая сделка расчёта) и quote/cycle_cash.rs (покупка потраченного натива) — решение 700.
//! От чего зависит: quote/exact_out_search.rs (fit — сам подбор), quote/pool_quote.rs (swap), pools/registry.rs (Entry), math/swap_cl.rs (Swapped), ctx.rs.
//! Настройки: dex.exact_out_fit_max_iters [bsc_dex] — не задана или 0: подбора нет, хоп отпадает с причиной (как раньше).

use alloy_primitives::{Address, U256};

use crate::core::types::{PoolKind, PoolState};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::math::swap_cl::Swapped;
use super::super::pools::families::Proto;
use super::super::pools::registry::Entry;
use super::pool_quote;

pub use super::exact_out_search::fit;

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
        (PoolState::Fictive(_), PoolKind::Fictive)
        | (PoolState::Crypto(_), PoolKind::Crypto)
        | (PoolState::LbBin(_), PoolKind::LbBin)
        | (PoolState::BasinWell(_), PoolKind::BasinWell)
        | (PoolState::SmartColDebt(_), PoolKind::SmartColDebt)
        | (PoolState::Proteus(_), PoolKind::Proteus)
        | (PoolState::Ekubo(_), PoolKind::Ekubo) => true,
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

/// Решение 700: вход, за который пул целиком отдаёт не меньше `want` (swap_out). Принимает: как swap_out. Возвращает: None —
/// такого входа нет, расчёт не удался или вход нулевой. Ошибок нет.
pub fn input_for(ctx: &Ctx, e: &Entry, token_in: Address, want: U256) -> Option<U256> {
    let s = swap_out(ctx, e, token_in, want).ok()?;
    (s.complete && s.amount_out >= want && !s.amount_in.is_zero()).then_some(s.amount_in)
}
