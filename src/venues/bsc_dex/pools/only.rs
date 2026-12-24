//! Файл: venues/bsc_dex/pools/only.rs
//! Что делает: решение 563 (этап 2 DEX ↔ DEX, Н7 и 4.1.3 проекта) — вход-фильтр проверок вселенной: у окружения
//! слушателей вселенной (Pools.only = Some) циклы проверок (сверка с квотером, налоги монет, пробы через исполнитель)
//! берут только пулы и токены отобранных и ждущих кругов (лениво — не десятки тысяч пулов вселенной); у рынка
//! Pools.only = None — фильтр пропускает всё, поведение прежнее (без выделения памяти и замков).
//! Наполняет набор владелец списка ждущих кругов (проход циклов вселенной, этап 5) — set.
//! Решение 639: фильтр — на ВХОДЕ каждого перебора (check_refs, check_matching), в том числе по сигналу «пул готов»
//! (check/fresh.rs due), и у крючков тоже. Раньше сигнал перебирал весь реестр вселенной (124 тысячи пулов) в каждом цикле
//! проверок — поток tokio был занят секундами, а сверялись и меряли крючки у всех подключённых пулов, а не у пулов кругов.
//! Кто вызывает: check/{fresh, quoter_cycle, cycle, pass_cycle, router_scan, tax_cycle}.rs.
//! От чего зависит: pools/listen.rs (Pools), core/types (PoolRef).
//! Настройки: нет.

use std::collections::HashSet;
use std::sync::{Arc, RwLock};

use alloy_primitives::Address;

use crate::core::types::PoolRef;

use super::listen::Pools;
use super::registry::Entry;

/// Пулы и токены отобранных и ждущих кругов вселенной. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Selected(Arc<RwLock<(HashSet<PoolRef>, HashSet<Address>)>>);

impl Selected {
    /// Решение 639: все ли эти пулы и токены уже в наборе. Ошибок нет.
    pub fn holds(&self, pools: &HashSet<PoolRef>, tokens: &HashSet<Address>) -> bool {
        let g = self.0.read().unwrap_or_else(|p| p.into_inner());
        pools.is_subset(&g.0) && tokens.is_subset(&g.1)
    }

    /// Заменяет набор. Принимает: пулы, токены. Ошибок нет.
    pub fn set(&self, pools: HashSet<PoolRef>, tokens: HashSet<Address>) {
        *self.0.write().unwrap_or_else(|p| p.into_inner()) = (pools, tokens);
    }
}

impl Pools {
    /// Пулы своего реестра, которые проверять: у рынка — все, у вселенной — отобранные. Ошибок нет.
    pub fn check_refs(&self) -> Vec<PoolRef> {
        match &self.only {
            None => self.reg.refs(),
            Some(s) => self.reg.own_among(&s.0.read().unwrap_or_else(|p| p.into_inner()).0),
        }
    }

    /// Записи тех же пулов, для которых `keep` — да (у рынка — registry.rs matching). Ошибок нет.
    pub fn check_matching(&self, keep: impl Fn(&Entry) -> bool) -> Vec<Arc<Entry>> {
        match &self.only {
            None => self.reg.matching(keep),
            Some(_) => self.check_refs().iter().filter_map(|r| self.reg.entry(r)).filter(|e| keep(e)).collect(),
        }
    }

    /// Проверять ли токен `t` (у рынка — да). Ошибок нет.
    pub fn keeps_token(&self, t: &Address) -> bool {
        self.only
            .as_ref()
            .is_none_or(|s| s.0.read().unwrap_or_else(|p| p.into_inner()).1.contains(t))
    }
}
