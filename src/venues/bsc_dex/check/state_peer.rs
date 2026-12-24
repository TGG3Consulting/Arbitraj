//! Файл: venues/bsc_dex/check/state_peer.rs
//! Что делает: решение 572 (этап 2 DEX ↔ DEX, 4.1.4а проекта) — итоги проверок вселенной пулов, засеянные рыночными:
//! налоги монеты, факты пула (газ проб, крючки, сверка с квотером, налоги в пуле) при промахе своего читаются у
//! рыночных Checks (peer), только чтение; поколение итогов вселенной = своё + рыночное. Рыночные итоги вселенная не
//! пишет (поколение рынка, решение 352, не меняется); факты пробы СВОИХ пулов — пишет на диск и поднимает (решение 631). У рыночных Checks peer = None — все чтения прежние.
//! Решение 631: факты и запись пула берутся у одного владельца. Газ, налоги и сверка — по монете записи, а она у вселенной
//! token0, у рынка — монета биржи. Реестр вселенной отдаёт пул рынка (свой снят: очистка реестра, resubscribe_reread.rs) —
//! и факты рыночные, а не прежние свои (own). Запись своя, а своих фактов ещё нет — рыночные берутся, только если монета та же
//! (same_side), иначе фактов нет: круг ждёт своей пробы.
//! Кто вызывает: check/state.rs (coin, pool_arc, hook_mark, pinned, generation), parts_universe.rs (with_market).
//! От чего зависит: check/state.rs (Checks, PoolFacts), pools/registry_peer.rs (is_peer), core/types (PoolRef).
//! Настройки: нет.

use std::sync::Arc;

use alloy_primitives::Address;

use crate::core::types::{CoinCheck, PoolRef};

use super::super::pools::registry::Registry;
use super::state::{Checks, PoolFacts};

/// Засев итогов вселенной: рыночные итоги и реестр вселенной — чей пул сейчас (None — у снимка и без реестра: свои факты
/// всегда главнее).
pub struct Peer {
    checks: Checks,
    reg: Option<Registry>,
}

impl Checks {
    /// Итоги вселенной, засеянные рыночными `peer` (только чтение). Ошибок нет.
    pub fn with_peer(peer: Checks) -> Checks {
        seeded(peer, None)
    }

    /// То же с реестром вселенной `reg`: факты — того же владельца, что запись пула (см. шапку). Ошибок нет.
    pub fn with_market(peer: Checks, reg: Registry) -> Checks {
        seeded(peer, Some(reg))
    }

    /// Рыночные итоги засева (None — у рынка и без бирж). Ошибок нет.
    pub fn peer(&self) -> Option<&Checks> {
        self.peer.as_deref().map(|p| &p.checks)
    }
}

fn seeded(checks: Checks, reg: Option<Registry>) -> Checks {
    let mut c = Checks::default();
    c.peer = Some(Arc::new(Peer { checks, reg }));
    c
}

/// Засев для снимка котировки (Checks::pinned): те же рыночные итоги; чьи факты — решено при снимке (snap). Ошибок нет.
pub(super) fn pinned(c: &Checks) -> Option<Arc<Peer>> {
    let checks = c.peer()?.clone();
    Some(Arc::new(Peer { checks, reg: None }))
}

/// Проверка монеты у рынка (при промахе своей). Ошибок нет.
pub(super) fn coin(c: &Checks, token: &Address) -> Option<CoinCheck> {
    c.peer().and_then(|p| p.coin(token))
}

/// Свои факты пула, без копии; у вселенной — только пока пул её, а не рынка (см. шапку). Ошибок нет.
pub(super) fn own(c: &Checks, r: &PoolRef) -> Option<Arc<PoolFacts>> {
    let f = c.pools.get(r)?;
    let reg = c.peer.as_deref().and_then(|p| p.reg.as_ref());
    reg.is_none_or(|g| !g.is_peer(r)).then_some(f)
}

/// Годятся ли вселенной рыночные факты пула: пул рыночный или монета у обеих записей одна. Ошибок нет.
fn same_side(c: &Checks, r: &PoolRef) -> bool {
    let Some(reg) = c.peer.as_deref().and_then(|p| p.reg.as_ref()) else { return true };
    if reg.is_peer(r) {
        return true;
    }
    let market = reg.peer().and_then(|m| m.entry(r));
    reg.entry(r).zip(market).is_some_and(|(own, market)| own.coin == market.coin)
}

/// Факты пула: свои, иначе рынка, если сторона та же (same_side); без копии. Ошибок нет.
pub(super) fn pool(c: &Checks, r: &PoolRef) -> Option<Arc<PoolFacts>> {
    own(c, r).or_else(|| c.peer().and_then(|p| p.pools.get(r)).filter(|_| same_side(c, r)))
}

/// Свои факты пула для снимка (Checks::pinned); рыночные не годятся по стороне — пустые: снимок их тоже не возьмёт.
/// Ошибок нет.
pub(super) fn snap(c: &Checks, r: &PoolRef) -> Option<Arc<PoolFacts>> {
    own(c, r).or_else(|| (!same_side(c, r)).then(Arc::default))
}

/// Поколение рыночных итогов (0 — нет peer). Ошибок нет.
pub(super) fn generation(c: &Checks) -> u64 {
    c.peer().map_or(0, |p| p.generation())
}
