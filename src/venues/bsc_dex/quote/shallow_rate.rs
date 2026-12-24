//! Файл: venues/bsc_dex/quote/shallow_rate.rs
//! Что делает: решение 640-б — курс встречного токена во входах отбора мелких пулов пары (shallow_build.rs, shallow_pick.rs). У вселенной с
//! курсом с шагом вход — поколение удержанной записи (pools/rate_held.rs): обмен «WETH — расчётная» в пределах шага пересчитывает одну
//! пару, а не все пары со встречным WETH. Нет записи — поколения пулов курса, своих и рынка. Рынок и вселенная без шага — как раньше.
//! Построитель и путь вне котировки берут одну и ту же запись, иначе отпечаток не совпал бы никогда.
//! Кто вызывает: quote/{shallow_build, shallow_pick}.rs. От чего зависит: pools/{rate_held, depth_rate, rate_turn, registry}.rs.
//! Настройки: через rate_held.rs rule.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use alloy_primitives::Address;

use super::super::ctx::Ctx;
use super::super::pools::rate_held::{self, Table};
use super::super::pools::registry::Registry;
use super::super::pools::{depth_rate, rate_turn};
use super::shallow_stamps::Pair;

/// Вход «курс»: поколение удержанной записи (0 — её нет) и (поколение, спит) пулов живого курса по возрастанию.
pub type Mark = (u64, Vec<(u64, bool)>);

/// Таблица удержанных курсов. None — курс с шагом не работает. Ошибок нет.
pub fn table(ctx: &Ctx, reg: &Registry) -> Option<Arc<Table>> {
    rate_held::rule(ctx).map(|_| reg.depth().held().table())
}

/// Вход «курс» пары со встречным `quote` (расчётная монета — пусто). Ошибок нет.
pub fn mark(reg: &Registry, t: Option<&Table>, quote: Address, usdt: Address) -> Mark {
    if quote == usdt {
        return (0, Vec::new());
    }
    let Some(t) = t else {
        return (0, reg.pair_stamp(quote, usdt));
    };
    if let Some(r) = t.record(usdt, quote) {
        return (r.generation(), Vec::new());
    }
    let mut v: Vec<(u64, bool)> = depth_rate::both(reg, quote, usdt).iter().map(|e| (e.state_gen, e.asleep)).collect();
    v.sort_unstable();
    (0, v)
}

/// Встречные токены, чей курс сменился с прошлого прохода: у записей — другое поколение (память — `seen`), у остальных — отмеченная пара
/// «X — расчётная» (`dirty`). Ошибок нет.
pub fn moved(t: Option<&Table>, seen: &mut HashMap<Address, u64>, dirty: &HashSet<Pair>, usdt: Address) -> HashSet<Address> {
    let Some(t) = t else {
        seen.clear();
        return dirty.iter().filter(|p| p.1 == usdt).map(|p| p.0).collect();
    };
    let now: HashMap<Address, u64> = t.records.iter().map(|(x, r)| (*x, r.generation())).collect();
    let changed = now.keys().chain(seen.keys()).filter(|x| now.get(*x) != seen.get(*x)).copied();
    let live = dirty.iter().filter_map(|p| rate_turn::other(usdt, p.0, p.1)).filter(|x| !now.contains_key(x));
    let out = changed.chain(live).collect();
    *seen = now;
    out
}
