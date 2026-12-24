//! Файл: core/reconcile/ledger_alarm.rs
//! Что делает: решение 613 (п. 1) — тревога «файл учёта не пишется». В каждом круге сверки писателю ledger.sqlite ставится
//! служебная строка (таблица meta — учёта в ней нет); срок ответа — ledger.reconcile_interval_s:
//! - ответа нет за срок или база отказала — system.ledger_stuck, одна на случай (журнал и уведомление);
//! - запись прошла — system.ledger_ok с длительностью, если тревога была.
//!
//! Сверка ответа не ждёт: проверка — своя задача, вторая не ставится, пока не ответила первая (очередь писателя не растёт).
//! Кто вызывает: core/reconcile.rs (run). От чего зависит: storage/ledger_db.rs (write), engine.rs, settings, notify.
//! Настройки: ledger.reconcile_interval_s (не задана — сверки и проверки нет).

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::core::engine::{Core, lk};
use crate::notify::human as hu;
use crate::settings::read::At;
use crate::storage::journal::Level;

/// Файл учёта не пишется.
pub const STUCK: &str = "system.ledger_stuck";
/// Файл учёта снова пишется.
pub const OK: &str = "system.ledger_ok";

/// Состояние проверки; клоны — одно и то же.
#[derive(Clone, Default)]
pub struct Alarm {
    /// Проверка ждёт ответа.
    busy: Arc<AtomicBool>,
    /// С какого момента файл не пишется; None — тревоги нет.
    since: Arc<Mutex<Option<Instant>>>,
}

impl Alarm {
    /// Ставит проверку отдельной задачей; прошлая ещё ждёт — ничего. Ошибок нет.
    pub fn check(&self, core: &Core) {
        let Ok(secs) = core.inner.deps.settings.integer("ledger.reconcile_interval_s", At::default()) else {
            return;
        };
        if self.busy.swap(true, Ordering::SeqCst) {
            return;
        }
        let (me, core) = (self.clone(), core.clone());
        tokio::spawn(async move {
            me.probe(&core, Duration::from_secs(secs)).await;
            me.busy.store(false, Ordering::SeqCst);
        });
    }

    /// Одна служебная запись: тревога по сроку или отказу, отбой по успеху. Ошибок нет.
    async fn probe(&self, core: &Core, limit: Duration) {
        let begun = Instant::now();
        let at = chrono::Utc::now().to_rfc3339();
        let mut write = Box::pin(core.inner.deps.db.ledger().write(move |c| {
            let sql = "INSERT INTO meta(key, value) VALUES('write_check', ?1) ON CONFLICT(key) DO UPDATE SET value = ?1";
            c.execute(sql, [at]).map(|_| ())
        }));
        let r = match tokio::time::timeout(limit, &mut write).await {
            Ok(r) => r,
            Err(_) => {
                let why = format!("нет ответа на запись дольше {} с", limit.as_secs());
                self.raise(core, begun, &why).await;
                write.await
            }
        };
        match r {
            Ok(()) => self.lift(core).await,
            Err(e) => self.raise(core, begun, &format!("база отказала в записи: {e}")).await,
        }
    }

    async fn raise(&self, core: &Core, begun: Instant, why: &str) {
        {
            let mut since = lk(&self.since);
            if since.is_some() {
                return;
            }
            *since = Some(begun);
        }
        let tg = hu::Msg::new(hu::STOP, "Файл учёта не пишется")
            .reason(why)
            .todo("проверить диск сервера: шаги сделок и переводы ждут записи и стоят до ответа базы")
            .render();
        say(core, Level::Error, STUCK, format!("ledger.sqlite: {why}"), &tg).await;
    }

    async fn lift(&self, core: &Core) {
        let Some(since) = lk(&self.since).take() else {
            return;
        };
        let secs = since.elapsed().as_secs();
        let tg = hu::Msg::new(hu::OK, "Файл учёта снова пишется").kv("Не писался", format!("{secs} с")).render();
        say(core, Level::Info, OK, format!("ledger.sqlite снова пишется, простой {secs} с"), &tg).await;
    }
}

/// Журнал и уведомление сразу: журнал лежит на том же диске и мог встать вместе с учётом.
async fn say(core: &Core, level: Level, code: &str, line: String, tg: &str) {
    let deps = &core.inner.deps;
    tokio::join!(deps.log(level, "core.ledger_stuck", None, line, None), deps.notify(code, None, tg));
}
