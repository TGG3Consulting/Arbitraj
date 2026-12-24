//! Файл: venues/bsc_dex/check/state_peer.rs
//! Что делает: решение 572 (этап 2 DEX ↔ DEX, 4.1.4а проекта) — итоги проверок вселенной пулов, засеянные рыночными:
//! налоги монеты, факты пула (газ проб, крючки, сверка с квотером, налоги в пуле) при промахе своего читаются у
//! рыночных Checks (peer), только чтение; поколение итогов вселенной = своё + рыночное. Рыночные итоги вселенная не
//! пишет (поколение рынка, решение 352, не меняется); факты пробы СВОИХ пулов — пишет на диск и поднимает (решение 631). У рыночных Checks peer = None — все чтения прежние.
//! Кто вызывает: check/state.rs (coin, pool_arc, hook_mark, generation), parts_universe.rs (with_peer).
//! От чего зависит: check/state.rs (Checks, PoolFacts), core/types (PoolRef).
//! Настройки: нет.

use std::sync::Arc;

use alloy_primitives::Address;

use crate::core::types::{CoinCheck, PoolRef};

use super::state::{Checks, PoolFacts};

impl Checks {
    /// Итоги вселенной, засеянные рыночными `peer` (только чтение). Ошибок нет.
    pub fn with_peer(peer: Checks) -> Checks {
        let mut c = Checks::default();
        c.peer = Some(Arc::new(peer));
        c
    }

    /// Рыночные итоги засева (None — у рынка и без бирж). Ошибок нет.
    pub fn peer(&self) -> Option<&Checks> {
        self.peer.as_deref()
    }
}

/// Проверка монеты у рынка (при промахе своей). Ошибок нет.
pub(super) fn coin(c: &Checks, token: &Address) -> Option<CoinCheck> {
    c.peer.as_deref().and_then(|p| p.coin(token))
}

/// Факты пула у рынка (при промахе своих), без копии. Ошибок нет.
pub(super) fn pool(c: &Checks, r: &PoolRef) -> Option<Arc<PoolFacts>> {
    c.peer.as_deref().and_then(|p| p.pools.get(r))
}

/// Поколение рыночных итогов (0 — нет peer). Ошибок нет.
pub(super) fn generation(c: &Checks) -> u64 {
    c.peer.as_deref().map_or(0, |p| p.generation())
}
