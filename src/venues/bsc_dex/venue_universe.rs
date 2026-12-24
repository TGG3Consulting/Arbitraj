//! Файл: venues/bsc_dex/venue_universe.rs
//! Что делает: решение 563 (этап 2 DEX ↔ DEX) — метод адаптера Venue::dex_universe: запуск службы вселенной пулов
//! площадки (pools/universe.rs) один раз на площадку; повторный вызов ничего не запускает. Служба сама следит за
//! dex_dex.enabled и настройками очереди служб (причины — журнал dex.universe и состояние службы).
//! Отдельный файл (а не venue_flash.rs этапа 6): venue.rs больше 200 строк — в нём только вызов; имя своё, чтобы ветки
//! этапов не правили один новый файл.
//! Этап 7: Venue::dex_universe_state — состояние вселенной для экрана «DEX ↔ DEX: вселенная» (UniStatus службы, память
//! кругов перебора, изменённые пулы); только чтение: вселенную не создаёт и службу не запускает.
//! Решение 579, этап 3: вместе со службой стартует касса DEX ↔ DEX (place_cash.rs) — при dex_dex.enabled в любом режиме.
//! Решение 640-а: служба идёт в своей среде tokio, если задана dex_dex.runtime_threads (uni_runtime.rs).
//! Кто вызывает: venue.rs (impl Venue — dex_universe, dex_universe_state).
//! От чего зависит: mod.rs (BscDex), parts_universe.rs, uni_runtime.rs, pools/universe.rs, quote/cycle_wait.rs (Memory).
//! Настройки: нет своих (служба читает dex_dex.*).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use serde_json::{Value, json};
use tokio::sync::Notify;

use crate::gateway::errors::GatewayResult;

use super::BscDex;

impl BscDex {
    /// Запуск службы вселенной площадки с толчком задачи циклов `kick` (один раз). Ошибок нет (Ok всегда).
    pub(super) fn universe_start(&self, kick: Arc<Notify>) -> GatewayResult<()> {
        let u = self.p.universe();
        if !u.started.swap(true, Ordering::AcqRel) {
            self.anchor_check(); // Этап 5 (суд С-5-1, Н2): якорь против dex.net_currency — в журнал при расхождении.
            // Решение 640-а: своя среда, если задана dex_dex.runtime_threads; касса и проход кругов — в основной.
            match super::uni_runtime::enter(&self.p) {
                Ok(Some((own, p))) => drop(own.spawn(super::pools::universe::run(p, kick))),
                Ok(None) => drop(tokio::spawn(super::pools::universe::run(self.p.clone(), kick))),
                Err(why) => {
                    self.note_runtime(why);
                    tokio::spawn(super::pools::universe::run(self.p.clone(), kick));
                }
            }
            tokio::spawn(super::place_cash::run(self.p.clone(), u.clone(), self.subs.clone())); // Решение 579, этап 3: касса.
        }
        Ok(())
    }

    /// Своя среда не создана — запись Error; служба идёт в основной. Ошибок нет.
    fn note_runtime(&self, why: String) {
        let ctx = self.p.ctx.clone();
        tokio::spawn(async move {
            let msg = format!("вселенная DEX ↔ DEX: своя среда не создана ({why}) — служба идёт в основной");
            ctx.log(crate::storage::journal::Level::Error, super::pools::universe::KIND, msg, None).await;
        });
    }

    /// Состояние вселенной для экрана (см. шапку). Вселенной нет — started = false и причина. Память кругов занята
    /// проходом — memory = null (замок не ждём). Ошибок нет.
    pub(super) fn universe_state(&self) -> Value {
        let Some(u) = self.p.universe.get() else {
            return json!({ "started": false, "reason": "вселенная не создана: задача циклов площадки её не запускала" });
        };
        let memory = u.scan.try_lock().ok().map(|m| {
            json!({ "kept": m.kept.len(), "waiting": m.waiting(), "pending": m.pending.len(), "no_depth": m.no_depth.len() })
        });
        let changed = u.changed.lock().unwrap_or_else(|p| p.into_inner()).len();
        json!({
            "started": u.started.load(Ordering::Acquire),
            "own_head": u.own.load(Ordering::Acquire),
            "status": u.status(),
            "memory": memory,
            "changed": changed,
        })
    }
}
