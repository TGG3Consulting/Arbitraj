//! Файл: venues/bsc_dex/quote/size_memory/bases.rs
//! Что делает: решение 642 — опорные отпечатки короба подбора (gateway/calc_share.rs): на каких входах в нём начат допуск
//! пулов. Короб держит допуск до конца подбора (usable_reuse.rs, graph_reuse.rs), поэтому запоминать котировку можно, только
//! пока входы те же, что при его начале.
//! Кто вызывает: quote/size_memory/memo.rs.
//! От чего зависит: quote/size_memory/stamp.rs.
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use alloy_primitives::Address;

use super::stamp::Stamp;

/// Чей опорный отпечаток: площадка, кошелёк, монета.
pub(super) type Owner = (&'static str, Option<String>, Address);

/// Отпечатки на момент первого допуска пулов в коробе подбора. None — входы за время подбора менялись (или не
/// отслеживаются): до конца подбора ничего не запоминается, даже если они вернулись к прежним, — в коробе мог остаться
/// допуск по промежуточным.
#[derive(Default)]
pub(super) struct Bases(Mutex<HashMap<Owner, Option<Arc<Stamp>>>>);

impl Bases {
    /// Опорный отпечаток; первый раз — `first`. Сверяет с `now`: разошлись — опоры больше нет; None — котировка без
    /// памяти, сверять нечего (предложенная без отпечатка снимает опору сама — lose). Возвращает: равен ли `now`. Ошибок нет.
    pub(super) fn steady(
        &self,
        o: Owner,
        now: Option<&Arc<Stamp>>,
        first: impl FnOnce() -> Option<Arc<Stamp>>,
    ) -> bool {
        let mut all = self.0.lock().unwrap_or_else(|p| p.into_inner());
        let base = all.entry(o).or_insert_with(first);
        let Some(now) = now else { return false };
        let same = base.as_ref().is_some_and(|b| **b == **now);
        if !same {
            *base = None;
        }
        same
    }

    /// Входы сменились или отпечаток не собрался: опоры до конца подбора нет. Ошибок нет.
    pub(super) fn lose(&self, o: Owner) {
        let mut all = self.0.lock().unwrap_or_else(|p| p.into_inner());
        all.insert(o, None);
    }
}
