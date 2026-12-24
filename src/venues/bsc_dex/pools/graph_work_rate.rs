//! Файл: venues/bsc_dex/pools/graph_work_rate.rs
//! Что делает: решение 640-б — карта графа вселенной и удержанный курс (rate_held.rs): какие пулы пересчитать, когда курс встречного X
//! меняется шагом, а не каждым обменом.
//! - reach — сами изменённые пулы; все зависимые X — только если поколение его записи не то, на котором они оценены (Work.rated); у X без
//!   записи — как раньше, при любом изменении пула «X — расчётная» (graph_work.rs expand);
//! - зависимые пулы РЫНКА — при любом изменении пула «X — расчётная»: их глубина лежит в книге рынка и посчитана по живому курсу
//!   (registry_peer.rs depth_r);
//! - market — все пулы рынка: в доводке полной сборки они оцениваются один раз для обеих карт. Рынок досчитывает слот и без нового
//!   поколения состояния, и карты, оценённые в разное время, разошлись бы ложно;
//! - settle — после оценок: на каких поколениях курса стоит карта. Круг не прошёл — отметки прежние, следующий всё повторит.
//!
//! Таблицы нет (рынок; курс с шагом не включён) — ровно expand.
//! Кто вызывает: pools/{graph_round, graph_full, rate_turn}.rs. От чего зависит: pools/{graph_work, rate_held, registry}.rs. Настройки: нет.

use std::collections::HashSet;

use alloy_primitives::Address;

use crate::core::types::PoolRef;

use super::graph_work::Work;
use super::rate_held::Table;
use super::rate_turn::other;
use super::registry::Registry;

impl Work {
    /// Что пересчитать при изменении `refs` (см. шапку). Принимает: реестр, изменённые пулы, таблицу, куда добавить. Ошибок нет.
    pub(super) fn reach(&self, reg: &Registry, refs: &HashSet<PoolRef>, t: Option<&Table>, out: &mut HashSet<PoolRef>) {
        let Some(t) = t else {
            return self.expand(reg, refs, out);
        };
        for (x, set) in &self.deps {
            if t.generation(x) != self.rated.get(x).copied().unwrap_or(0) {
                out.extend(set.iter().cloned());
            }
        }
        for r in refs {
            out.insert(r.clone());
            let now = reg.entry(r).map(|e| (e.coin, e.usdt));
            for (a, b) in [self.sides(r), now].into_iter().flatten() {
                let Some(x) = other(self.basis.usdt, a, b) else { continue };
                let by = if t.generation(&x) == 0 { &self.deps } else { &self.peers };
                out.extend(by.get(&x).into_iter().flatten().cloned());
            }
        }
    }

    /// Все пулы рынка (см. шапку). Ошибок нет.
    pub(super) fn market(&self, out: &mut HashSet<PoolRef>) {
        out.extend(self.peers.values().flatten().cloned());
    }

    /// Карта стоит на курсах таблицы `t` (см. шапку). Ошибок нет.
    pub(super) fn settle(&mut self, t: Option<&Table>) {
        let known = t.map(|t| self.deps.keys().map(|x| (*x, t.generation(x))).filter(|g| g.1 != 0).collect());
        self.rated = known.unwrap_or_default();
    }

    /// Встречные токены карты, кроме расчётной монеты. Ошибок нет.
    pub(super) fn counters(&self) -> impl Iterator<Item = Address> {
        self.deps.keys().copied()
    }

    /// Зависит ли от курса X хоть один пул карты. Ошибок нет.
    pub(super) fn depends(&self, x: &Address) -> bool {
        self.deps.contains_key(x)
    }

    /// Монета и встречный токен пула по прежней оценке. None — пула в карте нет. Ошибок нет.
    pub(super) fn sides(&self, r: &PoolRef) -> Option<(Address, Address)> {
        self.recs.get(r).map(|x| (x.coin, x.counter))
    }
}
