//! Файл: venues/bsc_dex/check/state_583.rs
//! Что делает: решение 583 — доступ к частям Checks, добавленным решением (вынесено из check/state.rs, критика реализации
//! В3): приоритет пробы (want, check/probe_want.rs), счётчики хода (progress, check/tax_progress.rs), факты с диска
//! (facts, check/facts_use.rs), обход фактов пулов и пулов с origin Disk, пачка правок одним замком (update_many, Н5),
//! время замера монет с итогом «налоги известны» (known_checked_at, check/tax_age_due.rs).
//! Кто вызывает: check/*, quote/cycle_scan.rs, тесты.
//! От чего зависит: check/state.rs (Checks), check/pool_facts_store.rs.
//! Настройки: нет.

use std::sync::Arc;

use crate::core::types::PoolRef;

use super::state::{Checks, PoolFacts};

impl Checks {
    /// Решение 583 (B): приоритет пробы площадки (check/probe_want.rs). Ошибок нет.
    pub fn want(&self) -> &super::probe_want::Want {
        &self.want
    }

    /// Решение 583 (C): счётчики хода пробы (check/tax_progress.rs). Ошибок нет.
    pub fn progress(&self) -> &super::tax_progress::Progress {
        &self.progress
    }

    /// Решение 583 (B): время замера монет с итогом «налоги известны» (для журнала хода, check/tax_age_due.rs). Ошибок нет.
    pub fn known_checked_at(&self) -> Vec<chrono::DateTime<chrono::Utc>> {
        let m = self.coins.read().unwrap_or_else(|p| p.into_inner());
        m.values()
            .filter(|c| matches!(c.taxes, crate::core::types::CheckState::Known(_) | crate::core::types::CheckState::OneShare(_)))
            .filter_map(|c| c.checked_at)
            .collect()
    }

    /// Решение 583 (A): факты пробы с диска (check/facts_use.rs). Ошибок нет.
    pub fn facts(&self) -> &super::facts_use::Disk {
        &self.facts
    }

    /// Решение 583 (A): обход фактов всех пулов этого хранилища. Ошибок нет.
    pub fn for_each_pool(&self, f: impl FnMut(&PoolRef, &PoolFacts)) {
        self.pools.for_each(f);
    }

    /// Решение 583 (A): пулы с origin Disk. Ошибок нет.
    pub fn for_each_disk(&self, mut f: impl FnMut(&PoolRef)) {
        let mut list = Vec::new();
        self.pools.for_each(|r, x| {
            if matches!(x.origin, Some(super::facts_use::Origin::Disk { .. })) {
                list.push(r.clone());
            }
        });
        list.iter().for_each(&mut f);
    }

    /// Решение 583 (A, Н5): правка многих пулов одним замком писателя, поколение +1 на пачку (pool_facts_store.rs).
    pub(super) fn update_many(&self, refs: &[PoolRef], f: impl FnMut(usize, &mut PoolFacts) -> bool) -> Vec<bool> {
        self.pools.update_many(refs, f, || self.bump())
    }

    /// То же, общий указатель (задача-сводка держит Weak). Ошибок нет.
    pub fn progress_arc(&self) -> Arc<super::tax_progress::Progress> {
        self.progress.clone()
    }
}
