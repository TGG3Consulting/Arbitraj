//! Файл: venues/bsc_dex/quote/size_memory/bases.rs
//! Что делает: решение 642 — опорные отпечатки короба подбора (gateway/calc_share.rs): на каких входах в нём начат допуск
//! пулов. Короб держит допуск до конца подбора (usable_reuse.rs, graph_reuse.rs), поэтому запоминать котировку можно, только
//! пока входы те же, что при его начале.
//! Кто вызывает: quote/size_memory/{mod, memo}.rs.
//! От чего зависит: quote/size_memory/stamp.rs, gateway/calc_share.rs.
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard};

use alloy_primitives::Address;

use super::stamp::Stamp;
use crate::gateway::calc_share;
use crate::venues::bsc_dex::quote::Quoting;

/// Чей опорный отпечаток: площадка, кошелёк, монета.
pub(super) type Owner = (&'static str, Option<String>, Address);

/// Владелец опоры для котировки площадки. Ошибок нет.
pub(super) fn owner(q: &Quoting, coin: Address) -> Owner {
    (q.ctx.place.id, q.ctx.account.clone(), coin)
}

/// Отпечатки на момент начала допуска пулов в коробе подбора: первая котировка монеты в подборе — всегда quote_for_size
/// (доля глубины h спрашивается после неё, core/costs.rs). None — входы за время подбора менялись или не отслеживаются: до
/// конца подбора ничего не запоминается, даже если они вернулись к прежним, — в коробе мог остаться допуск по промежуточным.
#[derive(Default)]
pub(super) struct Bases(Mutex<HashMap<Owner, Option<Arc<Stamp>>>>);

impl Bases {
    /// Опоры короба текущего подбора; None — короба нет. Ошибок нет.
    pub(super) fn current() -> Option<Arc<Bases>> {
        let share = calc_share::current().filter(|s| s.reuse())?;
        Some(share.get_or_put("bsc_dex.size_memory", Bases::default))
    }

    /// Начало допуска: первый отпечаток становится опорой, следующие её не меняют. Ошибок нет.
    pub(super) fn open(&self, o: Owner, first: Option<Arc<Stamp>>) {
        self.map().entry(o).or_insert(first);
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

    fn map(&self) -> MutexGuard<'_, HashMap<Owner, Option<Arc<Stamp>>>> {
        self.0.lock().unwrap_or_else(|p| p.into_inner())
    }
}
