//! Файл: core/cycle_near.rs
//! Что делает: решение 664 — подбор входа круга DEX ↔ DEX при большом потолке (займ до 1 000 000) вокруг общего поиска
//! (size_search.rs), не меняя его:
//! - до поиска — вход сигнала: проход вселенной уже нашёл лучший вход по тем же пулам (quote/cycle_opt.rs);
//! - после поиска — ещё одно уточнение у лучшей точки (size_peaks.rs near_best): общий поиск останавливается на доле
//!   size.tolerance_pct от НАИБОЛЬШЕГО входа, при 1 000 000 и 0,5 % это 5 000 — вход в сотни долларов оставался грубым, а при
//!   малом size.bisect_steps не находился вовсе. Ранний выход (337) решается заново по найденному.
//!
//! Включается полем Params.ext.near, его ставит только план круга (cycle_topup.rs prepare). У сделок с биржами поля нет.
//! Сверх общего поиска — не больше size.refine_steps + 1 расчётов (на записи — 2–4), в пределе size.max_evals.
//! Кто вызывает: core/cycle_topup.rs.
//! От чего зависит: core/{size_search, size_memo, size_peaks, size_early}.rs.
//! Настройки: через Params — size.refine_steps, size.max_evals, size.early_exit_margin_usd.

use rust_decimal::Decimal;

use super::size::{Curve, Fail, Found, Params};
use super::size_memo::Memo;

/// Подбор с памятью расчётов по параметрам. Принимает: кривую, параметры. Возвращает и ошибки: как size_search::search.
pub async fn search<C: Curve>(curve: &mut C, p: &Params) -> Result<Found<C::Data>, Fail> {
    if p.ext.near.is_none() || p.step <= Decimal::ZERO {
        return super::size_search::search(curve, p).await;
    }
    let mut m = Memo::new(curve, p.step, p.budget, p.max_evals)
        .with_share(p.par_points, p.reuse)
        .with_gate(p.ext.min_usd, p.ext.min_pct);
    run(&mut m, p).await
}

/// Подбор на готовой памяти (см. шапку). Поля near нет — ровно size_search::search_in. Возвращает и ошибки: как он.
pub async fn run<C: Curve>(m: &mut Memo<'_, C>, p: &Params) -> Result<Found<C::Data>, Fail> {
    let Some(input) = p.ext.near else {
        return Box::pin(super::size_search::search_in(m, p)).await;
    };
    if let Some(n) = m.units(input.max(Decimal::ZERO)) {
        m.profit(n.max(1)).await?;
    }
    let mut f = Box::pin(super::size_search::search_in(m, p)).await?;
    Box::pin(super::size_peaks::near_best(m, p)).await?;
    if let Some(best) = m.best().filter(|b| b.profit > f.best.profit) {
        (f.choice.qty, f.choice.profit) = (best.qty, best.profit);
        f.choice.min_qty = f.choice.min_qty.min(best.qty);
        f.best = best;
    }
    f.choice.evals = m.evals();
    f.early = f.early && super::size_early::below(m, p.early_floor);
    Ok(f)
}
