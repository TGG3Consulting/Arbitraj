//! Файл: venues/bsc_dex/pools/market_rule.rs
//! Что делает: решение 612 — память постоянного рынка (код ролей, пара, ленты, слоты баланса), которое вид читает один раз:
//! • ключ годности — сами значения настроек, от которых постоянное зависит (own), а не поколение хранилища: правка чужой
//!   настройки постоянное не сбрасывает, правка своей — сбрасывает и перечитывает один раз;
//! • own читает настройки из памяти хранилища, узел не спрашивает; список имён — у вида (brownfi_ladder.rs, nabla_load.rs,
//!   books/load.rs), сеть площадки (dex.chain) — всегда;
//! • put сверяет значения до и после чтения узла: свои настройки сменились за это время — StaleData, прочитанное не пишется.
//!
//! Постоянного нет, а идёт чтение перед ордером — его не читают: books/before_order.rs constant.
//! Кто вызывает: brownfi_ladder.rs, nabla_load.rs, books/load.rs. От чего зависит: settings/store.rs, settings_epoch.rs.
//! Настройки: dex.chain [площадка DEX]; остальные — списком вида.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Mutex, PoisonError};

use serde_json::Value;

use super::super::ctx::Ctx;
use super::super::settings_epoch;
use crate::gateway::errors::GatewayResult;
use crate::settings::scope::Scope;

/// Значения своих настроек вида (None — не задана), в порядке списка.
pub(super) type Own = Vec<Option<Value>>;

/// Что делает: читает из памяти настройки `dex` (область DEX `id`), `place` (площадка) и dex.chain. Ошибок нет.
pub(super) fn own(ctx: &Ctx, id: &str, dex: &[&str], place: &[&str]) -> Own {
    let scope = Scope::Dex(id.to_string());
    let at = ctx.at();
    let mine = dex.iter().map(|n| ctx.settings.get_exact(n, &scope));
    let venue = place.iter().chain(&["dex.chain"]).map(|n| ctx.settings.resolve(n, at.venue, at.coin));
    mine.chain(venue).collect()
}

/// Постоянное рынков по ключу вида (см. шапку).
pub(super) struct Memory<K, V>(Mutex<HashMap<K, (Own, V)>>);

impl<K: Eq + Hash, V: Clone> Memory<K, V> {
    /// Пустая память. Ошибок нет.
    pub(super) fn new() -> Self {
        Memory(Mutex::new(HashMap::new()))
    }

    /// Постоянное, прочитанное при тех же значениях `now`; None — нет или свои настройки другие. Ошибок нет.
    pub(super) fn get(&self, key: &K, now: &Own) -> Option<V> {
        let all = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        all.get(key).filter(|(own, _)| own == now).map(|(_, v)| v.clone())
    }

    /// Запоминает прочитанное. Принимает: окружение, ключ, значения (до, после) чтения узла, постоянное. Ошибки:
    /// StaleData — свои настройки сменились во время чтения (не записано).
    pub(super) fn put(&self, ctx: &Ctx, key: K, (before, after): (Own, Own), v: V) -> GatewayResult<()> {
        if before != after {
            return Err(settings_epoch::moved(ctx));
        }
        self.0.lock().unwrap_or_else(PoisonError::into_inner).insert(key, (before, v));
        Ok(())
    }

    /// Забывает постоянное (на цепи сменилось). Ошибок нет.
    pub(super) fn forget(&self, key: &K) {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).remove(key);
    }
}
