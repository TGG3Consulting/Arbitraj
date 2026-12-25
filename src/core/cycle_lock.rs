//! Файл: core/cycle_lock.rs
//! Что делает: решение 667 — замок монеты базы у круга за свои деньги и у обмена выручки кругов:
//! - кошелёк стоит только в строке «DEX ↔ DEX» — свой замок: монета биржевой торговли свободна, биржевая сделка этой монеты
//!   идёт рядом, а круг её не ждёт. Два круга на одной базе по-прежнему не идут вместе;
//! - тот же кошелёк стоит и у биржи — ещё и общий замок монеты (coin_ride.rs), как раньше: остаток монеты на кошельке один, и
//!   круг мог бы потратить монету, купленную для продажи на бирже.
//!
//! Замок снимается по release или вместе с Hold (сделка кончилась, задача оборвалась).
//! Кто вызывает: core/cycle_deal.rs, core/proceeds_deal.rs. От чего зависит: coin_ride.rs, settings/accounts (строки кошелька).
//! Настройки: нет (маппинг кошельков).

use std::collections::HashSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::core::types::VenueId;
use crate::settings::accounts::{ROW_DEX_DEX, ROW_PROBE};

use super::coin_key::CoinKey;
use super::engine::{Core, lk};

/// Базы, занятые кругами и обменом их выручки.
#[derive(Default)]
pub struct Locks(Mutex<HashSet<CoinKey>>);

/// Занятая база.
pub struct Hold {
    core: Core,
    key: CoinKey,
    /// Взят и общий замок монеты.
    shared: bool,
    held: AtomicBool,
}

/// Строки бирж, в которых стоит кошелёк `wallet` на площадке DEX `v`. Пусто — кошелёк только у кругов. Ошибок нет.
pub fn exchange_rows(core: &Core, v: &VenueId, wallet: &str) -> Vec<String> {
    let mut rows = core.inner.deps.settings.accounts().rows_of_at(wallet, &v.0);
    rows.retain(|r| r != ROW_DEX_DEX && r != ROW_PROBE);
    rows
}

/// Занять базу `key` кошельком `wallet`. None — занята. Ошибок нет.
pub fn take(core: &Core, v: &VenueId, wallet: &str, key: CoinKey) -> Option<Hold> {
    let shared = !exchange_rows(core, v, wallet).is_empty();
    if !lk(&core.inner.cycles.locks.0).insert(key.clone()) {
        return None;
    }
    if shared && !super::coin_ride::take(core, &key) {
        lk(&core.inner.cycles.locks.0).remove(&key);
        return None;
    }
    Some(Hold { core: core.clone(), key, shared, held: AtomicBool::new(true) })
}

impl Hold {
    /// Снять замок один раз. Ошибок нет.
    pub fn release(&self) {
        if !self.held.swap(false, Ordering::SeqCst) {
            return;
        }
        if self.shared {
            super::coin_ride::free_active(&self.core, &self.key);
        }
        lk(&self.core.inner.cycles.locks.0).remove(&self.key);
    }
}

impl Drop for Hold {
    fn drop(&mut self) {
        self.release();
    }
}
