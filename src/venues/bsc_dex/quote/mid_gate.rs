//! Файл: venues/bsc_dex/quote/mid_gate.rs
//! Что делает: решение 750 — путь графа, который сборка сделки или затраты всё равно отвергнут, в кандидаты не идёт, с причиной:
//! - внутренний токен пути — промежуточная, которая не проверена или с налогом (via_pools.rs mid_ok — то же правило, что
//!   exec/live.rs и exec/live_hops.rs). Раньше такой план считался исполнимым и вытеснял исправный путь;
//! - монета сделки нативная, а у пула её стороны газ обёртки не измерен или проба не прошла (native_gas.rs cost): раньше один
//!   такой путь гасил всю котировку. У пула, где обёртка — встречный токен записи, проба его не меряет (check/native_probe.rs).
//!
//! Итог по монете — один раз на котировку. Следующий путь берётся сразу, без dex.graph_exec_fallback.
//! Кто вызывает: quote/graph_route.rs.
//! От чего зависит: quote/via_pools.rs (mid_ok), quote/route_calc.rs (Leg), quote/vista_pricing.rs, check/state.rs (wrap_gas),
//! pools/mids.rs. Настройки: нет.

use std::collections::HashMap;

use alloy_primitives::Address;

use crate::core::types::Side;

use super::super::pools::mids::Mid;
use super::route_calc::Leg;
use super::via::Via;

/// Проверка путей одной котировки (см. шапку).
pub struct Gate {
    mids: Vec<Mid>,
    native: bool,
    seen: HashMap<Address, Result<(), String>>,
}

impl Gate {
    /// Принимает: расчёт путей, нативная ли монета сделки. Ошибок нет.
    pub fn new(v: &Via<'_>, native: bool) -> Gate {
        Gate { mids: v.q.mids.active(&v.q.ctx), native, seen: HashMap::new() }
    }

    /// Годен ли путь. Принимает: расчёт путей, ноги в порядке исполнения. Ошибки (текст): причина, почему путь пропущен.
    pub fn check(&mut self, v: &Via<'_>, legs: &[Leg]) -> Result<(), String> {
        for l in legs.iter().take(legs.len().saturating_sub(1)) {
            let mids = &self.mids;
            self.seen
                .entry(l.token_out)
                .or_insert_with(|| match mids.iter().find(|m| m.address == l.token_out) {
                    Some(m) => v.mid_ok(m),
                    None => Err(format!("промежуточная монета {} сейчас не включена", l.token_out)),
                })
                .clone()?;
        }
        if self.native { wrap(v, legs) } else { Ok(()) }
    }
}

/// Газ обёртки у пула стороны нативной монеты измерен. Ошибки (текст): причина.
fn wrap(v: &Via<'_>, legs: &[Leg]) -> Result<(), String> {
    let end = if v.side == Side::Buy { legs.last() } else { legs.first() };
    let Some(l) = end else { return Ok(()) };
    // Один рынок Vista обёртку не берёт (native_gas.rs cost).
    if legs.len() == 1 && super::vista_pricing::is_vista(&l.entry) {
        return Ok(());
    }
    let why = match &v.q.checks.pool_arc(&l.entry.pool.reference).wrap_gas {
        Some(Ok(_)) => return Ok(()),
        Some(Err(why)) => format!("проба WRAP/UNWRAP не прошла — {why}"),
        None => "газ обёртки (WRAP/UNWRAP) ещё не измерен".into(),
    };
    Err(format!("{} {}: {why}", l.entry.family.title, l.entry.ticker))
}
