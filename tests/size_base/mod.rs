//! Файл: tests/size_base/mod.rs
//! Что делает: ЭТАЛОН подбора объёма до t159 рев.1 — дословная копия search_in (core/size_search.rs), points
//! (core/size_points.rs) и refine (core/size_refine.rs) ветки 7c508a512; заменены только пути arb::core:: → arb::core:: и тип
//! итога (Base). Для сторожа «настройки t159 не заданы — подбор тот же» (tests/core_size_same_601.rs, tests/core_plan_same_603.rs). Не править: копия
//! и есть смысл сторожа. Плато (size_plateau.rs) закрыто внутри ядра — в копии его нет, в сверке оно не задано.
//! Кто вызывает: tests/core_size_same_601.rs.
//! От чего зависит: arb::core::{size, size_memo, size_bounds, size_par, size_scan, size_breaks, size_pct, size_early}.
#![allow(clippy::all, dead_code)]

pub mod plan;
mod points;

use arb::core::calc_detail::stage_detail;
use arb::core::size::{Curve, Fail, Params, Point, SizeChoice};
use arb::core::size_bounds::{lower, upper};
use arb::core::size_early::below;
use arb::core::size_memo::Memo;
use arb::core::size_par::refine_all;
use arb::core::size_refine::tolerance;
use arb::core::size_search::{BOUNDS, BREAKS, PCT, POINTS, REFINE, SCAN};
use points::{points, refine};
use rust_decimal::Decimal;

/// Итог подбора эталона (поля size::Found до t159 рев.1).
#[derive(Debug, Clone)]
pub struct Base<T> {
    pub best: Point<T>,
    pub choice: SizeChoice,
    pub early: bool,
    pub late: bool,
    pub pct_moved: bool,
    pub fallback: Option<Box<Point<T>>>,
}

/// Тот же поиск на готовых расчётах (решение 74: поиск без бюджета продолжает на них бисекцию, не считая точки
/// заново). Принимает: расчёты (шаг и бюджет — из p), параметры. Возвращает и ошибки: как search.
pub async fn search_in<C: Curve>(m: &mut Memo<'_, C>, p: &Params) -> Result<Base<C::Data>, Fail> {
    let guess = m
        .units(p.guess.max(Decimal::ZERO))
        .ok_or_else(|| Fail::Stop(format!("объём {} слишком велик", p.guess)))?;
    // Решение 265: этапы подбора — части подробного замера (calc_detail.rs; иначе — просто работа).
    // Ревью CI t157 (переполнение стека, tests/core_dry_mode.rs precheck_replans_live): части поиска — будущие в куче
    // (Box::pin), а не по значению в будущем search_in: иначе всё дерево поиска (границы, точки, уточнение, at_many,
    // refine_all, ветки решений 336–337) лежит в будущем вызывающего (profit::decide, cycle_plan, card, uncapped) и на
    // его стеке, если будущее строится или ведётся по значению. Логика и порядок расчётов не меняются.
    let bounds = Box::pin(stage_detail(|| BOUNDS.into(), async {
        let (hi, max_exact) = upper(m, guess, p.bisect_steps, p.bisect_probes).await?;
        let lo = lower(m, hi, p.bisect_steps, p.bisect_probes).await?;
        Ok::<_, Fail>((hi, max_exact, lo))
    }))
    .await;
    let (hi, max_exact, lo) = match bounds {
        Ok(b) => b,
        // Ревью t159 Н6: бисекция не нашла допустимого объёма, а участки по стакану B есть — по точке на участок.
        Err(e @ (Fail::TooSmall(_) | Fail::TooLarge(_) | Fail::OverBudget(_)))
            if !p.ext.sell_regions.is_empty() =>
        {
            let found = arb::core::size_scan::rescue(m, &p.ext.sell_regions);
            let ok = Box::pin(stage_detail(|| SCAN.into(), found)).await?;
            match (ok.first(), ok.last()) {
                (Some(a), Some(b)) => (*b, false, *a),
                _ => return Err(e),
            }
        }
        Err(e) => return Err(e),
    };
    // Решение 345 (ревью t159 Б2): мягкий срок — только после границ (границы им не обрываются).
    m.arm(p.ext.deadline);
    // Решение 337: при поле раннего выхода сначала границы и сетка, ниже пола — без изломов и уточнения.
    let (mut ok, early) = Box::pin(stage_detail(|| POINTS.into(), points(m, p, lo, hi))).await?;
    // Решение 343: допустимые точки участков — в общий список (их пики уточняются так же).
    let scan = !p.ext.sell_regions.is_empty() || (p.ext.no_formula && p.ext.above_pct.is_some());
    if scan && !early {
        let more = arb::core::size_scan::extra(m, p, lo, hi);
        ok.extend(Box::pin(stage_detail(|| SCAN.into(), more)).await?);
        ok.sort_unstable_by_key(|x| x.0);
        ok.dedup_by_key(|x| x.0);
    }
    let early = early || below(m, p.early_floor);
    let tol = tolerance(hi, p.tolerance_pct);
    let mut peaks = 0u32;
    // Решение 336: параллельные точки — все пики уточняются в ногу (те же точки, что по очереди).
    let par = m.par() > 1;
    let mut spans: Vec<(u64, u64)> = Vec::new();
    for i in 0..ok.len() {
        let left_ok = i == 0 || ok[i].1 >= ok[i - 1].1;
        let right_ok = i + 1 == ok.len() || ok[i].1 >= ok[i + 1].1;
        if !(left_ok && right_ok) || m.capped() || early {
            continue;
        }
        peaks += 1;
        let a = if i == 0 { ok[i].0 } else { ok[i - 1].0 };
        let b = if i + 1 == ok.len() {
            ok[i].0
        } else {
            ok[i + 1].0
        };
        if par {
            spans.push((a, b));
            continue;
        }
        Box::pin(stage_detail(
            || REFINE.into(),
            refine(m, a, b, p.refine_steps, tol),
        ))
        .await?;
    }
    if !spans.is_empty() {
        Box::pin(stage_detail(
            || REFINE.into(),
            refine_all(m, &spans, p.refine_steps, tol),
        ))
        .await?;
    }
    // Решение 344: изломы пулов DEX маршрута лучшей точки — после уточнения (не вытесняют его).
    if let Some(limit) = p.ext.breaks_max
        && !early
        && !m.capped()
    {
        let run = arb::core::size_breaks::run(m, p, (lo, hi), limit, tol);
        Box::pin(stage_detail(|| BREAKS.into(), run)).await?;
    }
    // Ревью t159 Н9: «остановлен пределом» — по обычному поиску (до точек порога %).
    let capped = m.capped();
    let mut best = m
        .best()
        .ok_or_else(|| Fail::Stop("ни один объём не посчитан".into()))?;
    // Решение 342: порог % — ограничение поиска (последним; нет проходящих — итог прежний).
    let (mut pct_moved, mut fallback) = (false, None);
    if p.ext.min_pct.is_some() && !early {
        let pick = arb::core::size_pct::best(m, p, tol);
        if let Some((b, fb)) = Box::pin(stage_detail(|| PCT.into(), pick)).await? {
            (best, fallback, pct_moved) = (b, fb, true);
        }
    }
    assert!(p.ext.plateau.is_none(), "плато в сверке не участвует");
    // Точка hi посчитана при поиске границы (в памяти) — предел расчётов её не трогает.
    let top = Box::pin(m.at(hi)).await?;
    let choice = SizeChoice {
        qty: best.qty,
        profit: best.profit,
        // Решение 343: допустимый объём ниже границы бисекции — наименьший допустимый.
        min_qty: m.qty(ok.first().map_or(lo, |x| x.0.min(lo))),
        max_qty: top.qty,
        budget: p.budget,
        at_budget_profit: top.profit,
        max_exact,
        evals: m.evals(),
        peaks,
        capped,
        why: String::new(),
        presell_cut: None,
    };
    Ok(Base {
        best,
        choice,
        early,
        late: m.late(),
        pct_moved,
        fallback,
    })
}
