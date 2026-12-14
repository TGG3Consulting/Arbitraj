//! Файл: replay/calcs.rs
//! Что делает: записанные расчёты направления (Calc в JSON) как вход прогона: затраты вывода и возврата, σ, время в
//! пути T, котировки сторон (ставка комиссии биржи, затраты котировки DEX), бюджет подбора (Calc.size.budget).
//! Источники: журнал core.candidate (data = Calc, core/card_job.rs), core.candidate_rejected (data = Calc лучшего
//! расчёта + signal_note, core/cand_signal_note.rs data; отказ без расчёта — не Calc), план сделки (Deal.plan,
//! момент — первое событие «План…», core/uncapped_recompute.rs decided_at). Берётся ближайший расчёт того же
//! направления НЕ ПОЗЖЕ момента (nearest).
//! Индекс (Index): по направлению — номера расчётов по времени, поиск — двоичный (тот же ответ, что nearest: расчёты
//! отсортированы по времени, db.rs load; иначе — тот же линейный поиск nearest). Без индекса поиск шёл по ВСЕМ
//! расчётам на каждую точку окна.
//! Кто вызывает: replay/db.rs (разбор), replay/eval.rs (Index), replay/run.rs.
//! От чего зависит: core/uncapped_replay_plan.rs (Plan), core/deal.rs, core/types (Direction).
//! Настройки: нет.

use std::collections::HashMap;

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
    all.iter().rev().find(|c| c.at <= t && &c.dir == d)
}

/// Индекс расчётов по направлению (см. шапку).
pub struct Index<'a> {
    all: &'a [CalcRec],
    /// Расчёты отсортированы по времени — двоичный поиск точен.
    sorted: bool,
    by: HashMap<&'a Direction, Vec<usize>>,
}

impl<'a> Index<'a> {
    /// Что делает: индекс по направлению. Принимает: расчёты. Ошибок нет.
    pub fn new(all: &'a [CalcRec]) -> Index<'a> {
        let mut by: HashMap<&Direction, Vec<usize>> = HashMap::new();
        for (i, c) in all.iter().enumerate() {
            by.entry(&c.dir).or_default().push(i);
        }
        let sorted = all.windows(2).all(|w| w[0].at <= w[1].at);
        Index { all, sorted, by }
    }

    /// Что делает: индекс без двоичного поиска — всегда линейный nearest (эталон прежней версии в тестах). Ошибок нет.
    pub fn linear(all: &'a [CalcRec]) -> Index<'a> {
        Index {
            all,
            sorted: false,
            by: HashMap::new(),
        }
    }

    /// Что делает: то же, что nearest(all, d, t). Ошибок нет.
    pub fn nearest(&self, d: &Direction, t: DateTime<Utc>) -> Option<&'a CalcRec> {
        if !self.sorted {
            return nearest(self.all, d, t);
        }
        let ix = self.by.get(d)?;
        // Последний расчёт направления в порядке среза с at <= t: при сортировке по времени — граница префикса.
        let k = ix.partition_point(|&i| self.all[i].at <= t);
        k.checked_sub(1).map(|k| &self.all[ix[k]])
    }
}
