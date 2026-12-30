//! Файл: venues/bsc_dex/quote/select_gate.rs
//! Что делает: решение 584 — допуск пула (quote/select.rs) с воротами нативного Uniswap V4 потребителя
//! (pools/v4_native_gate.rs Gate): usable_via (через короб подбора quote/usable_reuse.rs) и usable_via_with (с готовой
//! подготовкой глубины — quote/graph_legs.rs). Ворота — вне кэшируемого тела (ключ короба прежний: пул, сторона, газ плана,
//! поколение настроек; окружения счёта в нём нет) и ПОСЛЕ него: прежняя причина тела (например «газ обмена не измерен»)
//! остаётся прежней; нативный пул с измеренным газом без ворот потребителя — причина ворот. Не нативный пул — ворота «да»
//! без чтения настроек (И1: всё прежнее).
//! Потребители → ворота (design.md §2, 14 файлов, git grep select::usable):
//! - Gate::Ur (select::usable, по умолчанию): quote/direct.rs, smart_ways.rs, via_pools.rs, fluid_hop_paths.rs,
//!   exec/yield_basis_requote.rs; exec/live.rs, exec/live_hops.rs, quote/verify_decide.rs, quote/breaks.rs,
//!   quote/breaks_hook.rs — по форме маршрута (исполнитель — Gate::Exec, иначе Ur);
//! - Gate::Exec: quote/graph_legs.rs (usable_via_with) — хопы графа CEX ↔ DEX, форму решает quote/graph_exec.rs;
//! - Gate::Cycle: quote/cycle.rs, cycle_legs.rs, cycle_cash.rs — ноги круга / денежного круга.
//!
//! Решение 617: там же, вне кэшируемого тела, — правило кода крючка (quote/hook_code_gate.rs).
//! Кто вызывает: quote/select.rs (usable и реэкспорт), потребители выше.
//! От чего зависит: quote/{select, usable_reuse, hook_code_gate}.rs, pools/{v4_native_gate, depth_key, registry}.rs.
//! Настройки: dex.v4_native_exec [DEX пула] — через v4_native_gate.

use crate::core::types::Side;

use super::super::pools::depth_key::Prep;
use super::super::pools::registry::Entry;
use super::super::pools::v4_native_gate::{self, Gate};
use super::Quoting;
use super::pool_role::Role;
use super::select::Usable;

/// Что делает: допуск пула (select::usable) с воротами потребителя. Принимает: котировку, пул, сторону, знаки валюты,
/// ворота. Возвращает: как select::usable. Ошибки: как select::usable и причина ворот.
pub fn usable_via(q: &Quoting, e: &Entry, side: Side, usdt_decimals: u8, gate: Gate) -> Result<Usable, String> {
    usable_via_role(q, e, side, usdt_decimals, gate, Role::Whole)
}

/// Решение 750: usable_via пула пути — сторона пула по токену входа, пороги входа — по роли в сделке (quote/pool_role.rs).
/// Принимает: как usable_via, роль. Возвращает и ошибки: как usable_via.
pub fn usable_via_role(q: &Quoting, e: &Entry, side: Side, usdt_decimals: u8, gate: Gate, role: Role) -> Result<Usable, String> {
    let u = super::usable_reuse::usable(q, e, side, usdt_decimals, role)?;
    v4_native_gate::check(&q.ctx, e, gate)?;
    super::hook_code_gate::check_role(q, e, side, gate, role)?;
    Ok(u)
}

/// Что делает: select::usable_role с воротами потребителя (одна подготовка глубины на котировку графа). Принимает и
/// возвращает: как usable_with. Ошибки: как usable_with и причина ворот.
pub fn usable_via_with(
    q: &Quoting,
    e: &Entry,
    side: Side,
    usdt_decimals: u8,
    prep: Option<&Prep>,
    gate: Gate,
    role: Role,
) -> Result<Usable, String> {
    let u = super::select::usable_role(q, e, side, usdt_decimals, prep, role)?;
    v4_native_gate::check(&q.ctx, e, gate)?;
    super::hook_code_gate::check_role(q, e, side, gate, role)?;
    Ok(u)
}
