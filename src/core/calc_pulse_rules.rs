//! Файл: core/calc_pulse_rules.rs
//! Что делает: решение 582 (часть E; вынос из calc_pulse.rs — Б2 критики реализации) — правила сторожа «расчёты
//! встали» за окно N по снимкам счётчиков (judge) и подтверждение (fire, Н3 критики реализации): R4 «все пересчёты
//! площадки окна отложены по сроку» — только если отложены направления не меньше двух разных монет или R4 по этой
//! площадке был и в прошлом окне; R5 «старейший ниже Trade в очереди узла ждёт дольше T» — только если был и в прошлом
//! окне (одна медленная монета в тихом рынке и одно долгое ожидание не дают тревогу и чередование Stalled ↔ Resumed).
//! R1 — тики растут, а ни один пересчёт монеты не кончился при идущих; R2 — идут расчёты кандидатов, ни один не
//! кончился; R3 — поиск циклов DEX ↔ DEX идёт дольше N; R6 — старейшая живая отвязанная котировка DEX старше N.
//! Кто вызывает: core/calc_pulse.rs (run), tests/core_calc_pulse_582.rs.
//! От чего зависит: core/calc_pulse.rs (Pulse).
//! Настройки: нет своих (N и T передаёт calc_pulse.rs).

use std::time::Duration;

use super::calc_pulse::Pulse;

/// Сработавшее правило.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hit {
    /// R1: тиков за окно, пересчётов идёт.
    NoPasses { ticks: u64, inflight: u64 },
    /// R2: расчётов идёт.
    NoCalcs { inflight: u64 },
    /// R3: площадка, мс поиска циклов.
    CycleLong { venue: String, ms: u64 },
    /// R4: площадка, отложено за окно.
    AllLate { venue: String, late: u64 },
    /// R5: площадка, класс (номер в QueueSnap), мс старейшего.
    QueueOld { venue: String, class: usize, ms: u64 },
    /// R6: живых отвязанных, мс старейшей.
    Detached { alive: usize, ms: u64 },
}

/// Правила за окно (см. шапку). Принимает: снимок начала и конца окна, окно N, срок T. Возвращает: сработавшие.
/// Ошибок нет.
pub fn judge(prev: &Pulse, cur: &Pulse, n: Duration, t: Duration) -> Vec<Hit> {
    let mut hits = vec![];
    let ticks = cur.ticks.saturating_sub(prev.ticks);
    let passing = cur.passes.0.saturating_sub(cur.passes.1);
    if ticks > 0 && passing > 0 && cur.passes.1 == prev.passes.1 {
        hits.push(Hit::NoPasses { ticks, inflight: passing });
    }
    let calcs = cur.calcs.0.saturating_sub(cur.calcs.1);
    if calcs > 0 && cur.calcs.1 == prev.calcs.1 {
        hits.push(Hit::NoCalcs { inflight: calcs });
    }
    let n_ms = n.as_millis() as u64;
    for (v, c) in &cur.cycles {
        if let Some(ms) = c.running_ms.filter(|ms| *ms >= n_ms) {
            hits.push(Hit::CycleLong { venue: v.clone(), ms });
        }
    }
    for (v, [ready, late]) in &cur.dirs {
        let [r0, l0] = prev.dirs.get(v).copied().unwrap_or_default();
        if ready == &r0 && late > &l0 {
            hits.push(Hit::AllLate { venue: v.clone(), late: late - l0 });
        }
    }
    let t_ms = t.as_millis() as u64;
    for (v, q) in &cur.queues {
        if let Some((class, ms)) = q.oldest_below_trade().filter(|(_, ms)| *ms > t_ms) {
            hits.push(Hit::QueueOld { venue: v.clone(), class, ms });
        }
    }
    if let (alive, Some(age)) = cur.detached
        && age >= n
    {
        hits.push(Hit::Detached { alive, ms: age.as_millis() as u64 });
    }
    hits
}

/// Подтверждение правил (Н3): R4 — не меньше двух монет с отложенными по площадке за окно или R4 той же площадки в
/// прошлом окне; R5 — та же площадка в прошлом окне; остальные — как есть. Принимает: правила окна, правила прошлого
/// окна (без подтверждения), снимок конца окна. Возвращает: сработавшие. Ошибок нет.
pub fn fire(raw: &[Hit], before: &[Hit], cur: &Pulse) -> Vec<Hit> {
    raw.iter()
        .filter(|h| match h {
            Hit::AllLate { venue, .. } => {
                cur.late_coins.get(venue).is_some_and(|n| *n >= 2)
                    || before.iter().any(|b| matches!(b, Hit::AllLate { venue: v, .. } if v == venue))
            }
            Hit::QueueOld { venue, .. } => {
                before.iter().any(|b| matches!(b, Hit::QueueOld { venue: v, .. } if v == venue))
            }
            _ => true,
        })
        .cloned()
        .collect()
}
