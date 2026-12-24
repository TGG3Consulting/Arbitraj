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
//! Решение 579 (этап 2, таблица pg 5, cc 14): в режиме Площадки (П, рынка нет; зеркало Parts.place) уведомления
//! проверок вселенной (MarketEvent::Notice — налоги, сверка с квотером) — копией в канал ядра (send/stats.rs emit:
//! очередь «ждут места», решение 333): иначе в экземпляре без бирж они терялись. Вне П — как раньше (в ядро не идут;
//! живой BSC не меняется). Тревога «блок не растёт» — общая у голов Parts.heads и вселенной (node/head_poll.rs, решение 616).
//! Кто вызывает: pools/universe_live.rs.
//! От чего зависит: parts_universe.rs (Universe), parts.rs (stats, place), gateway/events.rs (MarketEvent).
//! Настройки: нет.

use std::sync::Arc;
use std::sync::atomic::Ordering;

use tokio::sync::{Notify, mpsc};

use crate::gateway::events::MarketEvent;

use super::super::parts::Parts;
use super::super::parts_universe::Universe;

/// Читает канал `rx` до закрытия (см. шапку). Принимает: канал, вселенную, толчок циклов, толчок отбора, Parts
/// площадки (канал ядра и зеркало режима). Ошибок нет.
pub async fn run(
    mut rx: mpsc::Receiver<MarketEvent>,
    u: Universe,
    kick: Arc<Notify>,
    select: Arc<Notify>,
    p: Parts,
) {
    while let Some(ev) = rx.recv().await {
        select.notify_one();
        if p.place.is_p() && matches!(ev, MarketEvent::Notice { .. }) {
            p.stats.emit(ev.clone());
        }
        if !u.own.load(Ordering::Acquire) {
            continue;
        }
        if let MarketEvent::Pool(p) = &ev {
            u.changed.lock().unwrap_or_else(|e| e.into_inner()).insert(p.reference.clone());
        }
        kick.notify_one();
    }
}
