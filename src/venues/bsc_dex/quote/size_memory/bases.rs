//! Файл: venues/bsc_dex/quote/size_memory/bases.rs
//! Что делает: решение 642 — опорные отпечатки короба подбора (gateway/calc_share.rs): на каких входах в нём начат допуск
//! пулов. Короб держит допуск до конца подбора (usable_reuse.rs, graph_reuse.rs), поэтому запоминать котировку можно, только
//! пока входы те же, что при его начале. Опору ставит первый из счётов точки — доля глубины или котировка (entry.rs give):
//! на продаже доля глубины идёт раньше котировки (core/costs_exit.rs). Страховка: места допуска в коробе уже есть, а опор
//! ещё не было — на чём он наполнен, неизвестно, и весь этот подбор ничего не запоминает.
//! Кто вызывает: quote/size_memory/{mod, memo}.rs.
//! От чего зависит: quote/size_memory/stamp.rs, quote/{usable_reuse, graph_reuse}.rs (SLOT), gateway/calc_share.rs.
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use alloy_primitives::Address;

use super::stamp::Stamp;
use crate::gateway::calc_share;
use crate::venues::bsc_dex::quote::{Quoting, graph_reuse, usable_reuse};

/// Чей опорный отпечаток: площадка, кошелёк, монета.
pub(super) type Owner = (&'static str, Option<String>, Address);

/// Владелец опоры для котировки площадки. Ошибок нет.
pub(super) fn owner(q: &Quoting, coin: Address) -> Owner {
    (q.ctx.place.id, q.ctx.account.clone(), coin)
}

/// Опоры по владельцам. None — входы за время подбора менялись или не отслеживаются: до конца подбора ничего не
/// запоминается, даже если они вернулись к прежним, — в коробе мог остаться допуск по промежуточным.
type Map = HashMap<Owner, Option<Arc<Stamp>>>;

/// Отпечатки на момент начала допуска пулов в коробе подбора.
pub(super) struct Bases {
    /// Короб наполнен раньше первой опоры (см. шапку): опор в нём не будет.
    late: bool,
    map: Mutex<Map>,
}

impl Bases {
    /// Опоры короба текущего подбора; None — короба нет. Ошибок нет.
    pub(super) fn current() -> Option<Arc<Bases>> {
        let share = calc_share::current().filter(|s| s.reuse())?;
        Some(share.get_or_put("bsc_dex.size_memory", || Bases {
            late: share.has(usable_reuse::SLOT) || share.has(graph_reuse::SLOT),
            map: Mutex::default(),
        }))
    }

    /// Начало допуска: первый отпечаток становится опорой, следующие её не меняют; короб наполнен раньше — опоры нет.
    /// Ошибок нет.
    pub(super) fn open(&self, o: Owner, first: Option<Arc<Stamp>>) {
        self.map().entry(o).or_insert(first.filter(|_| !self.late));
    }

    /// Равна ли опора отпечатку; разошлись — опоры больше нет. Ошибок нет.
    pub(super) fn steady(&self, o: Owner, now: &Stamp) -> bool {
        let mut all = self.map();
        let same = all.get(&o).is_some_and(|b| b.as_deref() == Some(now));
        if !same {
            all.insert(o, None);
        }
        same
    }

    /// Входы сменились или отпечаток не собрался: опоры до конца подбора нет. Ошибок нет.
    pub(super) fn lose(&self, o: Owner) {
        self.map().insert(o, None);
    }

    fn map(&self) -> MutexGuard<'_, Map> {
        self.map.lock().unwrap_or_else(|p| p.into_inner())
    }
}
