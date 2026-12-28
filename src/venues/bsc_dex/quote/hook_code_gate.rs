//! Файл: venues/bsc_dex/quote/hook_code_gate.rs
//! Что делает: решение 617 (крючки) — допуск пула с крючком, который влияет на обмен (группы B и C, решение 32), по коду
//! крючка из снимка фона (check/hook_code.rs), без узла; нативный и ERC-20, исполнитель и Universal Router — одинаково:
//! - код крючка сменился — пул закрыт, пока влияние крючка не измерено заново (check/cycle.rs); продажа монет, уже лежащих
//!   на кошельке (gateway/exit_scope.rs), не закрывается — монету надо отдать, сделку проверяет симуляция перед отправкой;
//! - продажа пути «биржа → DEX» (Checks::path_sale: котировка продажи, монета ещё не куплена) — крючок-прокси не берётся:
//!   монета едет минуты, владелец прокси успеет сменить правила; крючок, чей код фон ещё не прочитал, — тоже нет.
//!
//! Круги DEX ↔ DEX (Gate::Cycle) и покупка на DEX крючок-прокси берут: круг — одна транзакция, купленное продаёт биржа.
//! Группа A (без прав на обмен) и Alphix (его код закреплён dex.launch_roles) — без правила.
//! Кто вызывает: quote/select_gate.rs.
//! От чего зависит: check/{hook_code, state}.rs, pools/{hooks, registry, v4_native_gate}.rs.
//! Настройки: нет.

use crate::core::types::{HookGroup, Side};

use super::super::check::hook_code;
use super::super::pools::hooks::effective_group;
use super::super::pools::registry::Entry;
use super::super::pools::v4_native_gate::Gate;
use super::Quoting;
use super::pool_role::Role;

/// Допуск (см. шапку). Принимает: котировку, пул, сторону пула, ворота потребителя. Ошибки (текст): причина отказа.
pub fn check(q: &Quoting, e: &Entry, side: Side, gate: Gate) -> Result<(), String> {
    check_role(q, e, side, gate, Role::Whole)
}

/// Решение 750: то же с ролью пула в сделке (quote/pool_role.rs) — продажа монеты, что уже на кошельке, не закрывается и у
/// перевёрнутой записи её пула. Принимает: как check, роль. Ошибки (текст): причина отказа.
pub fn check_role(q: &Quoting, e: &Entry, side: Side, gate: Gate, role: Role) -> Result<(), String> {
    if !matches!(effective_group(e), Some(HookGroup::B | HookGroup::C)) {
        return Ok(());
    }
    let Some(hook) = e.pool.hooks.as_ref().map(|h| h.address).filter(|h| !h.is_zero()) else {
        return Ok(());
    };
    let seen = hook_code::get(q.ctx.place.id, hook);
    let exit = role.hook_free(side);
    if let Some(t) = seen.and_then(|s| s.changed)
        && !exit
        && q.checks.hook_mark(&e.pool.reference).1.is_none_or(|at| at <= t)
    {
        return Err(format!("код крючка {hook:#x} сменился {} UTC — ждём нового замера крючка", t.format("%d.%m %H:%M:%S")));
    }
    if gate == Gate::Cycle || !q.checks.path_sale() {
        return Ok(());
    }
    match seen {
        Some(s) if !s.ident.proxy() => Ok(()),
        Some(_) => Err(format!(
            "крючок {hook:#x} — обновляемый прокси: продажа пути «биржа → DEX» через него не берётся (решение 617)"
        )),
        None => Err(format!("код крючка {hook:#x} ещё не прочитан (фон) — продажа пути «биржа → DEX» ждёт его")),
    }
}
