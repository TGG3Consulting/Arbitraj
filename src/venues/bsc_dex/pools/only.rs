//! Файл: venues/bsc_dex/pools/only.rs
//! Что делает: решение 563 (этап 2 DEX ↔ DEX, Н7 и 4.1.3 проекта) — вход-фильтр проверок вселенной: у окружения
//! слушателей вселенной (Pools.only = Some) циклы проверок (сверка с квотером, налоги монет, пробы через исполнитель)
//! берут только пулы и токены отобранных и ждущих кругов (лениво — не десятки тысяч пулов вселенной); у рынка
//! Pools.only = None — фильтр пропускает всё, поведение прежнее (без выделения памяти и замков).
//! Наполняет набор владелец списка ждущих кругов (проход циклов вселенной, этап 5) — set.
//! Кто вызывает: check/quoter_cycle.rs, check/tax_cycle.rs, check/pass_cycle.rs (по строке в начале перебора).
//! От чего зависит: pools/listen.rs (Pools), core/types (PoolRef).
//! Настройки: нет.

use std::collections::HashSet;
use std::sync::{Arc, RwLock};

use alloy_primitives::Address;

use crate::core::types::PoolRef;

use super::listen::Pools;

/// Пулы и токены отобранных и ждущих кругов вселенной. Дешёво клонируется.
#[derive(Clone, Default)]
pub struct Selected(Arc<RwLock<(HashSet<PoolRef>, HashSet<Address>)>>);

impl Selected {
    /// Заменяет набор. Принимает: пулы, токены. Ошибок нет.
    pub fn set(&self, pools: HashSet<PoolRef>, tokens: HashSet<Address>) {
        *self.0.write().unwrap_or_else(|p| p.into_inner()) = (pools, tokens);
    }
}

impl Pools {
    /// Пулы `refs`, которые проверять (у рынка — все, тот же Vec). Ошибок нет.
    pub fn keep_refs(&self, refs: Vec<PoolRef>) -> Vec<PoolRef> {
        match &self.only {
            None => refs,
            Some(s) => {
                let g = s.0.read().unwrap_or_else(|p| p.into_inner());
                refs.into_iter().filter(|r| g.0.contains(r)).collect()
            }
        }
    }

    /// Проверять ли токен `t` (у рынка — да). Ошибок нет.
    pub fn keeps_token(&self, t: &Address) -> bool {
        self.only
            .as_ref()
            .is_none_or(|s| s.0.read().unwrap_or_else(|p| p.into_inner()).1.contains(t))
    }
}
