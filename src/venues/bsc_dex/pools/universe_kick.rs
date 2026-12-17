//! Файл: venues/bsc_dex/pools/universe_kick.rs
//! Что делает: решение 563 (этап 2б DEX ↔ DEX, 4.1.4 проекта «Запуск, толчки») — читатель СВОЕГО канала событий
//! слушателей вселенной (Pools.out вселенной; в ядро события вселенной не идут — core/tick.rs не затронут): событие пула
//! → пул в «изменившиеся» (Universe.changed — для перебора кругов, 4.3) и толчок задачи циклов площадки
//! (kick.notify_one — тот же Arc<Notify>, что ядро отдало в Venue::dex_universe); любое событие проверок (налоги монеты,
//! крючок), «недостоверно» — толчок; всегда — пробуждение отбора кругов для проверок (universe_select.rs). Notify копит
//! одно разрешение — частые события не множат проходы.
//! Толчок и «изменившиеся» — только когда циклы считаются на вселенной (Universe.own — экземпляр без бирж,
//! universe_link.rs cycle_quoting): в экземпляре с биржами проход циклов до этапа 5 идёт по рыночному графу, события
//! вселенной его не меняют — будить его ими значило бы лишние проходы на CPU рынка (рынок не задерживается).
//! Кто вызывает: pools/universe_live.rs.
//! От чего зависит: parts_universe.rs (Universe), gateway/events.rs (MarketEvent).
//! Настройки: нет.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio::sync::{Notify, mpsc};

use crate::gateway::events::MarketEvent;

use super::super::parts_universe::Universe;

/// Читает канал `rx` до закрытия (см. шапку). Ошибок нет.
pub async fn run(mut rx: mpsc::Receiver<MarketEvent>, u: Universe, kick: Arc<Notify>, select: Arc<Notify>) {
    while let Some(ev) = rx.recv().await {
        select.notify_one();
        if !u.own.load(Ordering::Acquire) {
            continue;
        }
        if let MarketEvent::Pool(p) = &ev {
            u.changed.lock().unwrap_or_else(|e| e.into_inner()).insert(p.reference.clone());
        }
        kick.notify_one();
    }
}
