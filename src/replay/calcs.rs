//! Файл: replay/calcs.rs
//! Что делает: записанные расчёты направления (Calc в JSON) как вход прогона: затраты вывода и возврата, σ, время в
//! пути T, котировки сторон (ставка комиссии биржи, затраты котировки DEX), бюджет подбора (Calc.size.budget).
//! Источники: журнал core.candidate (data = Calc, core/card_job.rs), core.candidate_rejected (data = Calc лучшего
//! расчёта + signal_note, core/cand_signal_note.rs data; отказ без расчёта — не Calc), план сделки (Deal.plan,
//! момент — первое событие «План…», core/uncapped_recompute.rs decided_at). Берётся ближайший расчёт того же
//! направления НЕ ПОЗЖЕ момента (nearest).
//! Кто вызывает: replay/db.rs (разбор), replay/run.rs (nearest).
//! От чего зависит: core/uncapped_replay_plan.rs (Plan), core/deal.rs, core/types (Direction).
//! Настройки: нет.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::deal::Deal;
use crate::core::types::Direction;
use crate::core::uncapped_replay_plan::Plan;

/// Записанный расчёт направления.
#[derive(Debug, Clone)]
pub struct CalcRec {
    pub dir: Direction,
    /// Время расчёта (Calc.at; у плана сделки — момент решения).
    pub at: DateTime<Utc>,
    pub plan: Plan,
    /// Бюджет подбора объёма (Calc.size.budget); None — не записан.
    pub budget: Option<Decimal>,
    /// Откуда: «journal:<id>» или «deal:<id>» — для отчёта и порядка при равном времени.
    pub src: String,
}

/// Что делает: расчёт из поля data записи журнала. Принимает: id записи, текст data. Возвращает: CalcRec; None —
/// в data нет расчёта (отказ без расчёта) или он не читается. Ошибок нет.
pub fn from_journal(id: &str, data: &str) -> Option<CalcRec> {
    let v: Value = serde_json::from_str(data).ok()?;
    let dir: Direction = serde_json::from_value(v.get("direction")?.clone()).ok()?;
    let at: DateTime<Utc> = serde_json::from_value(v.get("at")?.clone()).ok()?;
    let plan = Plan::parse(&v).ok()?;
    Some(CalcRec {
        dir,
        at,
        plan,
        budget: budget_of(&v),
        src: format!("journal:{id:0>12}"),
    })
}

/// Что делает: план сделки как записанный расчёт. Принимает: сделку учёта. Возвращает: CalcRec; None — план не
/// читается. Ошибок нет.
pub fn from_deal(d: &Deal) -> Option<CalcRec> {
    let plan = Plan::parse(&d.plan).ok()?;
    Some(CalcRec {
        dir: d.direction.clone(),
        at: crate::core::uncapped_recompute::decided_at(d),
        plan,
        budget: budget_of(&d.plan),
        src: format!("deal:{}", d.id),
    })
}

/// Бюджет подбора из Calc.size.budget. Ошибок нет (нет — None).
fn budget_of(v: &Value) -> Option<Decimal> {
    serde_json::from_value(v.get("size")?.get("budget")?.clone()).ok()
}

/// Что делает: ближайший записанный расчёт того же направления не позже момента. Принимает: расчёты (по времени),
/// направление, момент. Возвращает: расчёт или None. Ошибок нет.
pub fn nearest<'a>(all: &'a [CalcRec], d: &Direction, t: DateTime<Utc>) -> Option<&'a CalcRec> {
    all.iter().filter(|c| c.at <= t && &c.dir == d).last()
}
