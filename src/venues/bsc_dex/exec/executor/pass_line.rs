//! Файл: venues/bsc_dex/exec/executor/pass_line.rs
//! Что делает: строка факта пробы пула через исполнитель для экрана и причин (вынесено из pool_pass.rs — правило 200 строк);
//! решение 617 — «прошёл», чья привязка к коду крючка больше не держится (срок или смена кода), пишется как «не проверено».
//! Кто вызывает: pool_pass.rs (реэкспорт line), через него — exec/executor/{pool_gate, pass_view}.rs, check/pass_pool.rs.
//! От чего зависит: exec/executor/pool_pass.rs (Fact, State, Bound), check/hook_code.rs.
//! Настройки: нет.

use super::pool_pass::{Fact, State};

/// Строка факта для экрана и причин. Принимает: имя кошелька, факт (None — не было). Ошибок нет.
pub fn line(wallet: &str, fact: Option<&Fact>) -> String {
    let head = format!("исполнитель v3 кошелька «{wallet}»");
    let Some(f) = fact else {
        return format!(
            "{head}: не проверено (проба пула через исполнитель ещё не проводилась, решение 401)"
        );
    };
    let when = match f.block {
        Some(b) => format!("{} UTC, блок {b}", f.at.format("%d.%m %H:%M:%S")),
        None => format!("{} UTC", f.at.format("%d.%m %H:%M:%S")),
    };
    match &f.state {
        // Решение 617: срок факта или код крючка.
        State::Passed if f.hook.is_some_and(|b| b.old()) => {
            format!("{head}: не проверено (прошёл {when}, но проба старше двух hooks.recheck_interval_s — ждём новой)")
        }
        State::Passed if f.hook.is_some_and(|b| !b.holds()) => {
            format!("{head}: не проверено (прошёл {when}, но код крючка с тех пор сменился — ждём новой пробы)")
        }
        State::Passed => format!("{head}: проходит обе стороны ({when})"),
        State::Rejected { why, .. } => format!("{head}: отвергнут ({when}): {why}"),
        State::Unchecked(why) => format!("{head}: не проверено ({when}): {why}"),
    }
}
