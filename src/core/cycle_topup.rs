//! Файл: core/cycle_topup.rs
//! Что делает: решение 603 (t159 рев.1) — верх прибыли входа цикла DEX ↔ DEX по секущим уже посчитанных точек
//! (size_secant.rs), вокруг обычного подбора:
//! - prepare (только size.bound_mode = search): мягкий срок — доля size.soft_deadline_pct от начала подбора, если обе
//!   настройки срока заданы; цикл из белого списка — отказ NoRoute ниже входа сигнала считается «слишком мал»; цикл вне
//!   списка — монотонность не доказана, действует size.scan_above_pct;
//! - search: обычный подбор; найденный проходит порог — ответ сразу. Не проходит (search) — не больше
//!   size.bound_extra_evals расчётов в точках наибольшего верха, пока верх не ниже порога (доказано) или вход не найден;
//! - после ответа, своей задачей, — сверка точек с секущими и счётчики (без новых расчётов).
//!
//! Пределы кредиторов займа — изломы входа обычного подбора (cycle_size.rs) и границы кусков секущих.
//! Search — только при достаточной записи (size_ready.rs); иначе — как record, причина — в отказе плана (Use::explain).
//! Режим не задан — ровно cycle_near.rs search (664). Пулы сменились между точками — в верх идут только точки с отпечатком
//! лучшей; добор на смене прекращается.
//! Кто вызывает: core/cycle_plan.rs, тесты.
//! От чего зависит: core/{cycle_near, size_memo, size_secant, size_mode, size_extra, size_ready, size_bound_rec}.rs.
//! Настройки: size.bound_mode, size.bound_gap_usd, size.bound_extra_evals, size.bound_min_tight, size.soft_deadline_pct,
//! size.scan_above_pct.

use std::time::Instant;

use rust_decimal::Decimal;
use rust_decimal::prelude::ToPrimitive;
use serde_json::json;

use crate::core::types::{CycleQuote, Direction};
use crate::settings::store::Store;

use super::engine::Core;
use super::size::{Curve, Fail, Found, Params};
use super::size_bound_rec as rec;
use super::size_memo::Memo;
use super::size_mode::{Mode, Rule};
use super::size_secant::Secant;

/// Тип направления в ключах счётчиков.
const WAY: &str = rec::WAYS[3];

/// Режим верха цикла: правило и почему search не действует (size_ready.rs) — тогда правило уже record.
#[derive(Debug, Clone, Default)]
pub struct Use {
    pub rule: Option<Rule>,
    pub off: Option<String>,
}

impl Use {
    /// Отказ плана с причиной, почему верх не помогал. Ошибок нет.
    pub fn explain(&self, e: String) -> String {
        self.off.iter().fold(e, |e, why| format!("{e}; {why}"))
    }
}

/// Что делает: режим и правки параметров подбора (см. шапку). Принимает: настройки, параметры, расчёт на входе сигнала.
/// Возвращает: режим и вход, который цикл уже исполнил (None — правило отказов прежнее). Ошибок нет.
pub fn prepare(s: &Store, p: &mut Params, probe: &CycleQuote) -> (Use, Option<Decimal>) {
    p.ext.near = Some(probe.input); // решение 664: вход сигнала — точка подбора
    let Some(mut rule) = super::size_mode::rule(s) else {
        return (Use::default(), None);
    };
    let search = rule.mode == Mode::Search;
    let proof = probe.proof.as_ref().filter(|_| search);
    let off = proof.and_then(|p| super::size_ready::lack(&rule, WAY, &p.kinds));
    if off.is_some() {
        rule.mode = Mode::Record;
    }
    let done = proof.filter(|_| off.is_none()).map(|_| probe.input);
    if rule.mode == Mode::Search {
        let f = super::size_extra::flags(s);
        p.ext.deadline = super::size_extra::deadline(s, f.soft_pct, Instant::now());
        if done.is_none() {
            (p.ext.no_formula, p.ext.above_pct) = (true, f.above_pct);
        }
    }
    let rule = Some(rule);
    (Use { rule, off }, done)
}

/// Что делает: подбор входа с верхом (см. шапку). Принимает: ядро и направление (для счётчиков), кривую, параметры,
/// режим. Возвращает и ошибки: как size_search::search.
pub async fn search<C: Curve<Data = CycleQuote>>(
    (core, d): (&Core, &Direction),
    curve: &mut C,
    p: &Params,
    mode: &Use,
) -> Result<Found<CycleQuote>, Fail> {
    let Some(rule) = mode.rule.filter(|_| !rec::excluded(d)) else {
        return super::cycle_near::search(curve, p).await;
    };
    let (found, dots) = run(curve, p, rule).await?;
    let (core, d, early) = (core.clone(), d.clone(), found.early);
    tokio::spawn(async move { check(&core, &d, dots, rule, early) });
    Ok(found)
}

/// Посчитанные точки и виды пулов цикла; None — верх не строится.
pub type Dots = Option<(Secant, Vec<&'static str>)>;

/// Что делает: подбор и добор без ядра. Принимает: кривую, параметры, режим. Возвращает: итог и точки для сверки.
/// Ошибки: как size_search::search.
pub async fn run<C: Curve<Data = CycleQuote>>(
    curve: &mut C,
    p: &Params,
    rule: Rule,
) -> Result<(Found<CycleQuote>, Dots), Fail> {
    let mut m = Memo::new(curve, p.step, p.budget, p.max_evals)
        .with_share(p.par_points, p.reuse)
        .with_gate(p.ext.min_usd, p.ext.min_pct);
    let mut f = super::cycle_near::run(&mut m, p).await?;
    let min = p.ext.min_usd.unwrap_or_default();
    let limits = rule
        .topup()
        .filter(|_| rule.mode == Mode::Search && !f.early);
    if let Some((_, extra)) = limits.filter(|_| f.best.profit < min) {
        topup(&mut m, &mut f, p.step, min, extra).await;
    }
    let dots = secant(&m, &f.best.data);
    Ok((f, dots))
}

/// Точки памяти с отпечатком расчёта q. Ошибок нет.
fn secant<C: Curve<Data = CycleQuote>>(m: &Memo<'_, C>, q: &CycleQuote) -> Dots {
    let kinds = q.proof.as_ref()?.kinds.clone();
    let all = m.map.iter();
    let all = all.filter_map(|(n, r)| Some((*n, &r.as_ref().ok()?.data)));
    Some((Secant::new(q, all)?, kinds))
}

/// Добор непроходящего: расчёт в точке наибольшего верха, пока верх не ниже порога. Найден проходящий — он лучший.
/// Ошибок нет: сбой, смена пулов, предел — остановка.
async fn topup<C: Curve<Data = CycleQuote>>(
    m: &mut Memo<'_, C>,
    f: &mut Found<CycleQuote>,
    step: Decimal,
    min: Decimal,
    extra: u32,
) {
    for _ in 0..extra {
        let Some((s, _)) = secant(m, &f.best.data) else {
            return;
        };
        let Ok(Some(g)) = s.top() else { return };
        if g.u < min {
            return rec::bump_plain("cycle_proved");
        }
        let at = (g.at / step)
            .floor()
            .to_u64()
            .filter(|n| *n > g.a && *n < g.b);
        let n = at.unwrap_or(g.a + (g.b - g.a) / 2);
        // Вне предела size.max_evals: у добора свой предел.
        let Ok(q) = m.force(n).await else { return };
        let same = |a: &CycleQuote, b: &CycleQuote| {
            a.proof.as_ref().map(|p| p.stamp) == b.proof.as_ref().map(|p| p.stamp)
        };
        if !same(&q.data, &f.best.data) && q.profit <= f.best.profit {
            return rec::bump_plain("cycle_changed");
        }
        f.choice.evals = m.evals();
        if q.profit > f.best.profit {
            (f.choice.qty, f.choice.profit) = (q.qty, q.profit);
            f.best = q;
        }
        if f.best.profit >= min {
            return rec::bump_plain("cycle_found");
        }
    }
    rec::bump_plain("cycle_open");
}

/// Что делает: сверка точек с секущими и счётчики (после ответа). Принимает: ядро, направление, точки, режим, ранний
/// выход. Ошибок нет.
fn check(core: &Core, d: &Direction, dots: Dots, rule: Rule, early: bool) {
    let Some((gap, _)) = rule.topup() else {
        return rec::bump_plain(&format!("cycle_na_unset: {}", rule.missing()));
    };
    let Some((s, kinds)) = dots else {
        return rec::bump_plain("cycle_na");
    };
    let keys: Vec<String> = kinds.iter().map(|k| format!("{WAY} {k}")).collect();
    let (n, near, bad) = s.audit();
    // Тесная сверка рабочего (лучшего) входа: 0 ≤ верх − выход ≤ g в валюте сети (И10, size_bound_note.rs).
    let tight = near
        .and_then(|x| x.checked_mul(s.usd.0))
        .is_some_and(|x| x >= Decimal::ZERO && x <= gap);
    for (on, name) in [
        (n > 0, "checked"),
        (tight, "tight"),
        (n > 0 && early, "early"),
    ] {
        for k in keys.iter().filter(|_| on) {
            rec::add(k, name, 1);
        }
    }
    if let Some((x, out, top)) = bad {
        let what = format!("выход цикла {out} на входе {x} выше секущих {top}");
        let data =
            json!({ "input": x, "output": out, "upper": top, "slack": s.slack, "kinds": kinds });
        rec::violation(core, d, &keys, &what, data);
    }
}
