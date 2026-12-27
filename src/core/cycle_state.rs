//! Файл: core/cycle_state.rs
//! Что делает: состояние ядра для исполнения циклов DEX ↔ DEX (решение 124): «толчок» поиска (события пулов — tick.rs;
//! толчки, пришедшие во время поиска, сливаются в один повтор, как пересборка справочника) и память последней причины
//! по каждому циклу — чтобы журнал не повторял одно и то же на каждом блоке (запись — только при смене причины;
//! цикл ушёл из сигналов — память о нём стирается; причины на всю площадку — отдельным ключом venue_key, решение 139).
//! Решение 564 (С7, И8): ключ цикла канонический — последовательность (пул, токен входа шага), повёрнутая к наименьшему
//! элементу; база в ключ не входит: повороты одного круга — одна запись (оба обхода — по-прежнему разные ключи).
//! Решение 563 (Г-11): толчок площадки — Arc<Notify>: его же ядро отдаёт службе вселенной (Venue::dex_universe).
//! Решения 567, 571, 573: память ядра циклов по площадкам — паузы ключей (cycle_pause.rs), ошибки подряд по кошельку
//! (cycle_errors.rs), занятые кошельки и пулы (cycle_wallets.rs), резервы дневного лимита (day_reserve.rs), копилка и
//! обмен выручки (proceeds_pot.rs, proceeds_convert.rs) — поля этой структуры (у каждого ядра своя, без глобальных).
//! Решение 701: у площадки со своей вселенной (Venue::cycles_on_own_pools) события пулов рынка проход не будят.
//! Кто вызывает: core/inner.rs (поле cycles), core/tick.rs (market_changed), core/cycle_watch.rs.
//! От чего зависит: tokio (Notify), core/{cycle_pause, cycle_errors, cycle_wallets, day_reserve, proceeds_pot,
//! proceeds_convert}.rs (типы памяти).
//! Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, RwLock};

use tokio::sync::Notify;

use crate::core::types::{DexCycle, VenueId};
use crate::gateway::contract::VenueKind;

/// Состояние исполнения циклов.
#[derive(Default)]
pub struct CycleState {
    /// Толчок поиска циклов (новые состояния пулов; решение 563 — и служба вселенной).
    venues: HashMap<VenueId, Arc<Notify>>,
    /// Решение 701: площадки, чьи круги считаются на своих пулах: событие пула рынка их не будит. Пишет cycle_watch.rs run.
    own_pools: RwLock<HashSet<VenueId>>,
    /// Ключ цикла → последняя записанная в журнал причина / итог.
    told: Mutex<HashMap<String, String>>,
    /// Решение 567: паузы ключей циклов после отката.
    pub(super) pauses: super::cycle_pause::Pauses,
    /// Решение 567: ошибки циклов режима займа подряд по кошельку.
    pub(super) errors: super::cycle_errors::Errors,
    /// Решение 573: кошельки и пулы сделок в полёте.
    pub(super) busy: super::cycle_wallets::Busy,
    /// Решение 573 (Н22): резервы худшего убытка в дневном лимите.
    pub(super) reserve: super::day_reserve::Reserves,
    /// Решение 571: копилки выручки кошельков.
    pub(super) pot: super::proceeds_pot::Pots,
    /// Решение 571: обмены выручки (идут, неудачи подряд, пауза).
    pub(super) convert: super::proceeds_convert::Converts,
    /// Решение 667: базы, занятые кругами и обменом их выручки.
    pub(super) locks: super::cycle_lock::Locks,
}

/// Ключ цикла (решение 564, С7, И8): «площадка:канон», канон — шаги (пул, токен входа) по кругу, повёрнутые к
/// наименьшему элементу; база не входит (повороты — один ключ, оба обхода — разные). Ошибок нет.
pub fn key(c: &DexCycle) -> String {
    let steps: Vec<String> = c
        .hops
        .iter()
        .map(|h| format!("{:?}/{:#x}", h.pool, h.token_in))
        .collect();
    let start = (0..steps.len()).min_by_key(|&i| &steps[i]).unwrap_or(0);
    let canon: Vec<&str> = steps[start..]
        .iter()
        .chain(&steps[..start])
        .map(String::as_str)
        .collect();
    format!("{}:{}", c.venue.0, canon.join(">"))
}

/// Ключ памяти причины на всю площадку, а не на цикл (решение 139: нет кошелька «DEX ↔ DEX», поиск циклов не удался).
/// Не начинается с «площадка:», поэтому retain его не стирает, когда циклы уходят из сигналов. Принимает: площадку,
/// вид причины. Ошибок нет.
pub fn venue_key(v: &crate::core::types::VenueId, what: &str) -> String {
    format!("@{}:{what}", v.0)
}

impl CycleState {
    pub fn registered(kinds: &[(VenueId, VenueKind)]) -> Self {
        Self {
            venues: kinds
                .iter()
                .filter(|(_, k)| *k == VenueKind::Dex)
                .map(|(v, _)| (v.clone(), Arc::new(Notify::new())))
                .collect(),
            ..Default::default()
        }
    }

    pub(super) fn lane(&self, v: &VenueId) -> Option<&Arc<Notify>> {
        self.venues.get(v)
    }

    pub fn changed(&self, v: &VenueId) {
        if let Some(lane) = self.lane(v) {
            lane.notify_one();
        }
    }

    /// Решение 701: круги площадки — на своих пулах; толкает их только служба вселенной. Ошибок нет.
    pub fn on_own_pools(&self, v: &VenueId) {
        self.own_pools.write().unwrap_or_else(|p| p.into_inner()).insert(v.clone());
    }

    /// Событие пула рынка (tick.rs): толчок — только площадке, чьи круги считаются по рынку (решение 701). Ошибок нет.
    pub fn market_changed(&self, v: &VenueId) {
        if !self.own_pools.read().unwrap_or_else(|p| p.into_inner()).contains(v) {
            self.changed(v);
        }
    }

    /// Новый текст по циклу? true — запомнен, писать в журнал; false — тот же, что в прошлый раз. Ошибок нет.
    pub fn fresh(&self, key: &str, text: &str) -> bool {
        let mut m = self.told.lock().unwrap_or_else(|p| p.into_inner());
        if m.get(key).is_some_and(|t| t == text) {
            return false;
        }
        m.insert(key.to_string(), text.to_string());
        true
    }

    /// Забыть циклы, которых больше нет среди кандидатов (площадка — префикс ключа). Ошибок нет.
    pub fn retain(&self, venue: &str, alive: &HashSet<String>) {
        let p = format!("{venue}:");
        self.told
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .retain(|k, _| !k.starts_with(&p) || alive.contains(k));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::FutureExt;

    /// Решение 701: событие пула рынка будит только площадку, чьи круги считаются по рынку; прочие толчки — обе.
    #[test]
    fn market_pool_events_do_not_wake_a_venue_with_its_own_universe() {
        let (own, market) = (VenueId("eth_dex".into()), VenueId("bsc_dex".into()));
        let s = CycleState::registered(&[(own.clone(), VenueKind::Dex), (market.clone(), VenueKind::Dex)]);
        let woken = |v: &VenueId| s.lane(v).unwrap().notified().now_or_never().is_some();
        s.market_changed(&own);
        assert!(woken(&own), "служба вселенной ещё не запущена — прежний толчок");
        s.on_own_pools(&own);
        for _ in 0..3 {
            s.market_changed(&own);
            s.market_changed(&market);
        }
        assert!(!woken(&own) && woken(&market));
        s.changed(&own);
        assert!(woken(&own), "итог сделки и обмен выручки будят как раньше");
    }
}
