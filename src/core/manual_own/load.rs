//! Файл: core/manual_own/load.rs
//! Что делает: решение 587 (п. 6) — записи «Ручного управления» из базы при запуске сверяются со сделками учёта (сделки уже
//! загружены). Закрытие пишет сделку раньше, чем убирает её алерт, поэтому падение между записями оставляет лишнюю запись:
//! - алерт или «Беру на себя» закрытой сделки — не показывать: иначе ввод по ней можно было бы повторить;
//! - алерт остановленной сделки — не показывать: у остановленной свои кнопки;
//! - «Беру на себя» при шаге «остановлена» (след прежнего ожидания монеты) — шаг возвращается в «Беру на себя»; сделка, исход
//!   продажи которой ещё выясняется после перезапуска, не трогается (restart_resolve.rs ждёт её остановленной);
//! - «ждёт решения человека» без алерта — на экране её не видно и закрыть нечем: становится остановленной с обычными кнопками,
//!   кроме сделки, которую бот ещё выясняет после перезапуска (restart_resolve.rs доведёт её сам или поставит алерт);
//!   «Беру на себя» без записи не трогается: после «Вернуть боту» это норма.
//!
//! Кто вызывает: manual.rs (load).
//! От чего зависит: deal.rs, ledger.rs (save), restart_resolve.rs, circle_legacy.rs, engine.rs.
//! Настройки: нет.

use crate::core::deal::{Deal, Step};
use crate::core::engine::{Core, lk};
use crate::core::types::{ManualHolding, StuckAlert};

/// Что сделать с записью из базы по шагу сделки в учёте (None — сделки в учёте нет). Ошибок нет.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fit {
    /// Показать, как есть.
    Keep,
    /// Не показывать.
    Skip,
    /// Показать и вернуть шаг «Беру на себя».
    TakeOver,
}

/// Алерт из базы. Принимает: шаг сделки. Ошибок нет.
pub fn alert(step: Option<Step>) -> Fit {
    match step {
        Some(Step::Closed | Step::Halted) => Fit::Skip,
        _ => Fit::Keep,
    }
}

/// «Беру на себя» из базы. Принимает: шаг сделки, выясняется ли она после перезапуска. Ошибок нет.
pub fn holding(step: Option<Step>, resolving: bool) -> Fit {
    match step {
        Some(Step::Closed) => Fit::Skip,
        Some(Step::Halted) if !resolving => Fit::TakeOver,
        _ => Fit::Keep,
    }
}

/// Раскладывает записи из базы по памяти ядра и правит шаги сделок (см. шапку). Принимает: ядро, алерты, «Беру на себя».
/// Возвращает: id алертов, чья проверка баланса прервана перезапуском. Ошибок нет: база — в журнал (ledger::save).
pub async fn apply(
    core: &Core,
    alerts: Vec<(StuckAlert, Deal)>,
    holdings: Vec<(ManualHolding, Deal)>,
) -> Vec<String> {
    let step = |id: &str| lk(&core.inner.deals).get(id).map(|d| d.step);
    let mut interrupted = vec![];
    for (a, d) in alerts {
        if alert(step(&a.deal_id)) == Fit::Skip {
            continue;
        }
        if !a.visible() {
            interrupted.push(a.id.clone());
        }
        lk(&core.inner.alerts).insert(a.id.clone(), (a, d));
    }
    for (h, d) in holdings {
        let fit = holding(step(&h.deal_id), crate::core::restart_resolve::resolving(&h.deal_id));
        if fit == Fit::Skip {
            continue;
        }
        if fit == Fit::TakeOver {
            let t = "После перезапуска: монеты у человека («Беру на себя») — шаг восстановлен";
            set_step(core, &h.deal_id, Step::TakenOver, t).await;
        }
        lk(&core.inner.holdings).insert(h.id.clone(), (h, d));
    }
    // Сначала «ждёт решения и уже не выясняется», потом алерты: выяснение ставит алерт раньше, чем снимает свою отметку, —
    // поставленный им алерт здесь уже виден.
    let waits: Vec<String> = lk(&core.inner.deals)
        .values()
        .filter(|d| d.step == Step::WaitingHuman && !crate::core::circle_legacy::is_cycle(d))
        .filter(|d| !crate::core::restart_resolve::resolving(&d.id))
        .map(|d| d.id.clone())
        .collect();
    let shown: Vec<String> = lk(&core.inner.alerts).values().map(|(a, _)| a.deal_id.clone()).collect();
    for id in waits.into_iter().filter(|id| !shown.contains(id)) {
        if step(&id) == Some(Step::WaitingHuman) {
            let t = "После перезапуска: сделка ждала решения человека, а её запись с кнопками не сохранилась — остановлена, кнопки — у остановленной сделки";
            set_step(core, &id, Step::Halted, t).await;
        }
    }
    interrupted
}

/// Меняет шаг сделки учёта со строкой в хронологии и сохраняет. Ошибок нет: сделки нет — ничего.
async fn set_step(core: &Core, id: &str, step: Step, note: &str) {
    let d = lk(&core.inner.deals).get(id).cloned();
    let Some(mut d) = d else { return };
    d.step = step;
    d.note(note);
    Box::pin(crate::core::ledger::save(core, &d)).await;
}
