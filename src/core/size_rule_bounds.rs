//! Файл: core/size_rule_bounds.rs
//! Что делает: границы объёма подбора — size.bounds_by_rules (решение 644). Без настройки — прежние upper и lower
//! (size_bounds.rs), байт в байт. С настройкой у направления с одной стороной DEX бисекция идёт той же дорогой
//! (size_bisect.rs), но объём судит проба по правилам (size_rules.rs) — без котировки DEX. Потом полный расчёт найденной
//! границы и соседнего объёма бисекции: оба ответили так же — граница та же, что у прежней бисекции (признак монотонен, на этом
//! стоит и она). Не сошлось (глубина DEX, минимум возврата, не хватило size.bisect_steps, нет данных) — прежняя целиком.
//! DEX → биржа: верх — прежний (бюджет зависит от цены DEX), по правилам — только низ.
//! Число расчётов меньше, поэтому size.max_evals позже кончается. В пробах — только память: стаканы и справочник бирж.
//! Кто вызывает: core/size_search.rs.
//! От чего зависит: size_bounds.rs, size_bisect.rs, size_refine.rs, size_memo.rs, size_rule_judge.rs, size_rule_note.rs,
//! calc_timing.rs.
//! Настройки: size.bounds_by_rules (Params.ext), size.bisect_steps, size.bisect_probes, size.tolerance_pct (Params).

use std::time::Instant;

use super::calc_timing::{self, Timing};
use super::size::{Curve, Fail, Params};
use super::size_bisect::{Judge, Mark, low, top};
use super::size_bounds::{self, above_min, ceiling};
use super::size_memo::Memo;
use super::size_refine::tolerance;
use super::size_rule_judge::Rules;
use super::size_rule_note::{self as note, Side, Why};

/// Обе границы: (наибольший объём, найден ли точно, наименьший).
type Bounds = (u64, bool, u64);

/// Границы подбора. Принимает: расчёты, оценку (шагов), параметры. Ошибки: как у size_bounds.rs upper и lower.
pub async fn both<C: Curve>(m: &mut Memo<'_, C>, guess: u64, p: &Params) -> Result<Bounds, Fail> {
    let (steps, k) = (p.bisect_steps, p.bisect_probes);
    // Сетка продажи масштабируемой монеты — свои объёмы шагов: там прежний путь.
    if p.ext.by_rules
        && m.sell_grid.is_none()
        && let Some(found) = by_rules(m, guess, p).await?
    {
        return Ok(found);
    }
    let (hi, exact) = size_bounds::upper(m, guess, steps, k).await?;
    Ok((hi, exact, size_bounds::lower(m, hi, steps, k).await?))
}

/// Границы пробами; верх пробами не нашёлся — он прежний, низ — нет: None, прежняя бисекция целиком. Ошибки: как both.
async fn by_rules<C: Curve>(
    m: &mut Memo<'_, C>,
    guess: u64,
    p: &Params,
) -> Result<Option<Bounds>, Fail> {
    let (steps, k) = (p.bisect_steps, p.bisect_probes);
    let mut first = true;
    let (hi, exact) = match rule_top(m, guess, (steps, k), &mut first).await? {
        Some((lo, hi)) => ceiling(m, steps, lo, hi).await?,
        None => size_bounds::upper(m, guess, steps, k).await?,
    };
    above_min(m, hi).await?;
    let tol = tolerance(hi, p.tolerance_pct);
    let lo = rule_low(m, hi, (steps, k, tol), &mut first).await?;
    Ok(lo.map(|lo| (hi, exact, lo)))
}

/// Верх по правилам, подтверждённый полным расчётом: итог бисекции. None — нужна прежняя. Принимает: расчёты, оценку,
/// (шагов, проб за шаг), не учтён ли подбор в счётчике. Ошибки: Stop.
async fn rule_top<C: Curve>(
    m: &mut Memo<'_, C>,
    guess: u64,
    (steps, k): (u32, u32),
    first: &mut bool,
) -> Result<Option<(u64, Option<u64>)>, Fail> {
    let mut j = Rules::new(m, None);
    let found = quiet(top(&mut j, guess, steps, k)).await;
    let Some(asked) = j.asked() else {
        return Ok(None);
    };
    note::search(std::mem::take(first));
    let Ok((lo, hi)) = found else {
        note::back(Side::Top, Why::NoData, 0);
        return Ok(None);
    };
    // Сначала верх: сверх бюджета полный расчёт до DEX не доходит.
    if let Some(n) = hi
        && m.mark(n).await? != Mark::Large
    {
        note::back(Side::Top, Why::Neighbour, asked.per);
        return Ok(None);
    }
    if lo > 0 && m.mark(lo).await? == Mark::Large {
        note::back(Side::Top, Why::Bound, asked.per);
        return Ok(None);
    }
    note::kept(Side::Top, asked.saved(&[lo]));
    Ok(Some((lo, hi)))
}

/// Низ по правилам — так же; ещё принимает ширину уточнения. None — нужна прежняя бисекция. Ошибки: Stop.
async fn rule_low<C: Curve>(
    m: &mut Memo<'_, C>,
    hi: u64,
    (steps, k, tol): (u32, u32, u64),
    first: &mut bool,
) -> Result<Option<u64>, Fail> {
    let mut j = Rules::new(m, Some(hi));
    let found = quiet(low(&mut j, hi, steps, k)).await;
    let Some(asked) = j.asked() else {
        return Ok(None);
    };
    note::search(std::mem::take(first));
    let Ok((lo, n)) = found else {
        note::back(Side::Low, Why::NoData, 0);
        return Ok(None);
    };
    // Шагов бисекции не хватило, и до «меньше минимума» дальше ширины уточнения: допустимое ниже границы прежний путь
    // посчитал бы пробами верха — идём им.
    if n - lo > tol {
        note::back(Side::Low, Why::Steps, 0);
        return Ok(None);
    }
    if m.par() > 1 {
        m.at_many(&[lo, n]).await;
    }
    if lo > 0 && m.mark(lo).await? != Mark::Small {
        note::back(Side::Low, Why::Neighbour, asked.per);
        return Ok(None);
    }
    if m.mark(n).await? == Mark::Small {
        note::back(Side::Low, Why::Bound, asked.per);
        return Ok(None);
    }
    note::kept(Side::Low, asked.saved(&[lo, n]));
    Ok(Some(n))
}

/// Пробы — вне замера этапов: иначе в «Кандидатах» они считались бы котировками DEX. Ошибок нет.
async fn quiet<F: Future>(work: F) -> F::Output {
    calc_timing::scope(Timing::new(Instant::now()), work).await
}
