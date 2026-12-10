//! Файл: core/market_lock.rs
//! Что делает: решение 507 — замер замка рынка ядра (Inner::market). Взятия rd/wr рынка идут через макросы
//! `market_rd!` / `market_wr!`: у каждого места вызова свой статический счётчик (файл:строка, вид), в нём — самое долгое
//! ожидание замка, самое долгое удержание и число взятий за интервал. На горячем пути — одна загрузка признака
//! (Relaxed) и, при включённом замере, два Instant::now и три атомика; ни замков, ни выделений памяти (место
//! записывается в общий список один раз — при первом взятии). Раз в log.market_lock_s секунд задача `run` пишет одну
//! запись журнала core.market_lock (Info) — места, где замок брали за интервал, по убыванию худшего удержания, и
//! обнуляет счётчики. Не задана или 0 — признак выключен: замер не идёт и не пишется.
//! Кто вызывает: макросы — места взятия рынка в core/*; run — core/engine.rs (задача при запуске ядра).
//! От чего зависит: engine.rs (rd, wr), deps.rs (журнал), settings (подписка на изменения).
//! Настройки: log.market_lock_s.

use std::ops::{Deref, DerefMut};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, RwLock};
use std::time::{Duration, Instant};

use serde_json::json;
use tokio::sync::broadcast::error::RecvError;

use crate::settings::read::At;
use crate::storage::journal::Level;

use super::engine::{Core, lk, rd, wr};

/// Имя настройки интервала.
const NAME: &str = "log.market_lock_s";

/// Замер включён (log.market_lock_s > 0). Выключен — взятия без Instant.
static ON: AtomicBool = AtomicBool::new(false);

/// Места, где замок брали хотя бы раз при включённом замере (дописываются один раз на место).
static SITES: Mutex<Vec<&'static Site>> = Mutex::new(Vec::new());

/// Счётчики одного места взятия. Создаётся макросом как static.
pub struct Site {
    file: &'static str,
    line: u32,
    kind: &'static str,
    listed: AtomicBool,
    wait_ns: AtomicU64,
    hold_ns: AtomicU64,
    count: AtomicU64,
}

impl Site {
    /// Новое место. Принимает: файл, строку, вид («rd» / «wr»). Ошибок нет.
    pub const fn new(file: &'static str, line: u32, kind: &'static str) -> Site {
        Site {
            file,
            line,
            kind,
            listed: AtomicBool::new(false),
            wait_ns: AtomicU64::new(0),
            hold_ns: AtomicU64::new(0),
            count: AtomicU64::new(0),
        }
    }

    /// Ожидание замка: максимум и счёт; первое взятие — в список мест. Ошибок нет.
    fn waited(&'static self, d: Duration) {
        if !self.listed.load(Relaxed) && !self.listed.swap(true, Relaxed) {
            lk(&SITES).push(self);
        }
        self.wait_ns.fetch_max(d.as_nanos() as u64, Relaxed);
        self.count.fetch_add(1, Relaxed);
    }
}

/// Обёртка взятия: при включённом замере на отпускании пишет удержание месту. Читается как сам замок.
pub struct Timed<G> {
    g: G,
    at: Option<(&'static Site, Instant)>,
}

impl<G: Deref> Deref for Timed<G> {
    type Target = G::Target;
    fn deref(&self) -> &G::Target {
        &self.g
    }
}

impl<G: DerefMut> DerefMut for Timed<G> {
    fn deref_mut(&mut self) -> &mut G::Target {
        &mut self.g
    }
}

impl<G> Drop for Timed<G> {
    /// Удержание — от взятия до отпускания (замок отпускается сразу после этой функции, полем g). Ошибок нет.
    fn drop(&mut self) {
        if let Some((s, t)) = self.at {
            s.hold_ns.fetch_max(t.elapsed().as_nanos() as u64, Relaxed);
        }
    }
}

/// Чтение с замером (через `market_rd!`). Принимает: замок, место. Возвращает: обёртку чтения. Ошибок нет.
pub fn read<'a, T>(l: &'a RwLock<T>, s: &'static Site) -> Timed<std::sync::RwLockReadGuard<'a, T>> {
    if !ON.load(Relaxed) {
        return Timed { g: rd(l), at: None };
    }
    let t0 = Instant::now();
    let g = rd(l);
    let t1 = Instant::now();
    s.waited(t1 - t0);
    Timed {
        g,
        at: Some((s, t1)),
    }
}

/// Запись с замером (через `market_wr!`). Принимает: замок, место. Возвращает: обёртку записи. Ошибок нет.
pub fn write<'a, T>(
    l: &'a RwLock<T>,
    s: &'static Site,
) -> Timed<std::sync::RwLockWriteGuard<'a, T>> {
    if !ON.load(Relaxed) {
        return Timed { g: wr(l), at: None };
    }
    let t0 = Instant::now();
    let g = wr(l);
    let t1 = Instant::now();
    s.waited(t1 - t0);
    Timed {
        g,
        at: Some((s, t1)),
    }
}

/// Взятие рынка на чтение с замером места вызова. Аргумент — замок (`core.inner.market`).
#[macro_export]
macro_rules! market_rd {
    ($l:expr) => {{
        static SITE: $crate::core::market_lock::Site =
            $crate::core::market_lock::Site::new(file!(), line!(), "rd");
        $crate::core::market_lock::read(&$l, &SITE)
    }};
}

/// Взятие рынка на запись с замером места вызова. Аргумент — замок (`core.inner.market`).
#[macro_export]
macro_rules! market_wr {
    ($l:expr) => {{
        static SITE: $crate::core::market_lock::Site =
            $crate::core::market_lock::Site::new(file!(), line!(), "wr");
        $crate::core::market_lock::write(&$l, &SITE)
    }};
}

/// Задача записи замера. Работает, пока жив канал настроек. Ошибок нет.
pub async fn run(core: Core) {
    // Подписка — до чтения: изменение между чтением и ожиданием не теряется.
    let mut rx = core.inner.deps.settings.subscribe();
    let mut since = Instant::now();
    loop {
        let Some(every) = interval(&core) else {
            ON.store(false, Relaxed);
            match rx.recv().await {
                Ok(_) | Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => return,
            }
        };
        if !ON.swap(true, Relaxed) {
            // Счёт — с момента включения.
            take();
            since = Instant::now();
        }
        tokio::select! {
            // Срок — от начала интервала (since): смена другой настройки его не сдвигает.
            _ = tokio::time::sleep_until((since + every).into()) => {
                write_log(&core, since.elapsed()).await;
                since = Instant::now();
            }
            r = rx.recv() => {
                if let Err(RecvError::Closed) = r {
                    return;
                }
            }
        }
    }
}

/// Интервал (log.market_lock_s > 0). None — не задана или 0. Ошибок нет.
fn interval(core: &Core) -> Option<Duration> {
    core.inner
        .deps
        .settings
        .integer(NAME, At::default())
        .ok()
        .filter(|s| *s > 0)
        .map(Duration::from_secs)
}

/// Снимает и обнуляет счётчики мест: (место, вид, худшее ожидание мкс, худшее удержание мкс, взятий). Ошибок нет.
fn take() -> Vec<(String, &'static str, u64, u64, u64)> {
    let sites: Vec<&'static Site> = lk(&SITES).clone();
    let mut out: Vec<_> = sites
        .into_iter()
        .filter_map(|s| {
            let n = s.count.swap(0, Relaxed);
            let w = s.wait_ns.swap(0, Relaxed) / 1000;
            let h = s.hold_ns.swap(0, Relaxed) / 1000;
            (n > 0).then(|| (format!("{}:{}", s.file, s.line), s.kind, w, h, n))
        })
        .collect();
    out.sort_by(|a, b| b.3.cmp(&a.3).then(b.2.cmp(&a.2)));
    out
}

/// Одна запись core.market_lock за интервал. Ничего не брали — записи нет. Ошибок нет.
async fn write_log(core: &Core, took: Duration) {
    let rows = take();
    let Some(top) = rows.first() else {
        return;
    };
    let max_wait = rows.iter().map(|r| r.2).max().unwrap_or(0);
    let msg = format!(
        "замок рынка за {:.0} с: худшее удержание {} мкс ({} {}), худшее ожидание {} мкс",
        took.as_secs_f64(),
        top.3,
        top.1,
        top.0,
        max_wait
    );
    let sites: Vec<_> = rows
        .iter()
        .map(|(at, k, w, h, n)| json!({ "at": at, "kind": k, "max_wait_us": w, "max_hold_us": h, "count": n }))
        .collect();
    let d = Some(json!({ "seconds": took.as_secs_f64(), "sites": sites }));
    core.inner
        .deps
        .log(Level::Info, "core.market_lock", None, msg, d)
        .await;
}
