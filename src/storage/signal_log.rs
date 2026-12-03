//! Файл: storage/signal_log.rs
//! Что делает: этап 3 полного цикла (решение владельца 03.12.2026) — файлы журнала сигналов и решений БЕЗ свёртки:
//! <data-dir>/signal_log/<время начала, unix мс>.jsonl.zst, сжатие zstd, одна строка — одно решение по кандидату (вход
//! или отказ) или по циклу DEX ↔ DEX (формат строки — core/signal_line.rs). Запись — в отдельном потоке: вызывающий
//! только кладёт в очередь готовую задачу (Job — замыкание, которое уже владеет данными решения); превращение в текст
//! JSON (сериализация) идёт здесь, в потоке записи, а не на пути расчёта. Смена файла — раз в signal_log.rotate_s;
//! уборка (при смене файла и при запуске потока): файлы старше signal_log.keep_days и, пока занято больше
//! signal_log.max_mb, — самые старые закрытые; места нет и после уборки — строка не пишется и считается (no_space).
//! Предел очереди и счёт потерь — у вызывающего (core/signal_rec.rs: signal_log.queue_max, gateway/lost_log.rs); здесь —
//! счётчик ждущих (queued), записанных (written), не записанных из-за места (no_space), занятое место (used) и причина,
//! почему не пишется (off).
//! Кто вызывает: core/inner.rs (start), core/signal_rec.rs (send, queued), api/signal_log.rs (status — через ядро), тесты.
//! От чего зависит: settings (store, read), zstd.
//! Настройки: signal_log.rotate_s, signal_log.zstd_level, signal_log.max_mb, signal_log.keep_days — читаются потоком
//! записи на каждую строку (меняются на лету); не задана любая — строка не пишется, причина в off.

use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde::Serialize;
use tokio::sync::mpsc;

use crate::settings::read::At;
use crate::settings::store::Store;

/// Задача записи: замыкание владеет данными решения и строит строку JSON в потоке записи (None — строки нет).
pub type Job = Box<dyn FnOnce() -> Option<String> + Send>;

/// Счётчики потока записи (общие с вызывающим).
#[derive(Default)]
struct Counts {
    queued: AtomicUsize,
    written: AtomicU64,
    no_space: AtomicU64,
    used: AtomicU64,
    off: Mutex<Option<String>>,
}

/// Состояние для экрана (GET /api/signal_log).
#[derive(Debug, Clone, Serialize)]
pub struct Status {
    /// Ждут записи сейчас.
    pub queued: usize,
    /// Записано строк с запуска.
    pub written: u64,
    /// Не записано из-за места (signal_log.max_mb и после уборки) с запуска.
    pub no_space: u64,
    /// Занято файлами папки, байт.
    pub used_bytes: u64,
    /// Почему поток записи не пишет (не задана настройка); None — пишет или строк ещё не было.
    pub off: Option<String>,
}

/// Файлы журнала сигналов. Дешёво клонируется.
#[derive(Clone)]
pub struct SignalFiles {
    tx: mpsc::UnboundedSender<Job>,
    counts: Arc<Counts>,
}

impl SignalFiles {
    /// Что делает: запускает поток записи. Принимает: папку журнала сигналов, настройки. Ошибок нет: сбой — в лог.
    pub fn start(dir: PathBuf, settings: Store) -> Self {
        let counts = Arc::new(Counts::default());
        counts.used.store(scan(&dir), Ordering::Relaxed);
        let (tx, rx) = mpsc::unbounded_channel();
        let c = counts.clone();
        std::thread::Builder::new()
            .name("signal-log".into())
            .spawn(move || writer(rx, dir, settings, c))
            .map_err(|e| tracing::error!(%e, "не удалось запустить запись журнала сигналов"))
            .ok();
        Self { tx, counts }
    }

    /// Сколько задач ждёт записи. Ошибок нет.
    pub fn queued(&self) -> usize {
        self.counts.queued.load(Ordering::Relaxed)
    }

    /// Что делает: кладёт задачу в очередь (не ждёт, не сериализует). Предел очереди проверяет вызывающий.
    /// Принимает: задачу. Ошибок нет: поток записи остановлен — задача теряется (причина уже в логе процесса).
    pub fn send(&self, job: Job) {
        self.counts.queued.fetch_add(1, Ordering::Relaxed);
        if self.tx.send(job).is_err() {
            self.counts.queued.fetch_sub(1, Ordering::Relaxed);
        }
    }

    /// Состояние для экрана. Ошибок нет.
    pub fn status(&self) -> Status {
        let c = &self.counts;
        Status {
            queued: c.queued.load(Ordering::Relaxed),
            written: c.written.load(Ordering::Relaxed),
            no_space: c.no_space.load(Ordering::Relaxed),
            used_bytes: c.used.load(Ordering::Relaxed),
            off: c.off.lock().unwrap_or_else(|p| p.into_inner()).clone(),
        }
    }
}

/// Настройки потока записи (все обязательны).
struct Cfg {
    rotate: Duration,
    level: i32,
    max_bytes: u64,
    keep: Duration,
}

/// Читает настройки. Ошибка — текст «не задана …» для экрана.
fn cfg(s: &Store) -> Result<Cfg, String> {
    let int = |n: &str| {
        s.integer(n, At::default())
            .map_err(|_| format!("не задана {n}"))
    };
    Ok(Cfg {
        rotate: Duration::from_secs(int("signal_log.rotate_s")?),
        level: int("signal_log.zstd_level")? as i32,
        max_bytes: int("signal_log.max_mb")?.saturating_mul(1024 * 1024),
        keep: Duration::from_secs(int("signal_log.keep_days")?.saturating_mul(86_400)),
    })
}

/// Открытый файл: кодировщик, время начала, путь, байт на диске при последнем сбросе.
struct Open {
    enc: zstd::Encoder<'static, File>,
    started: SystemTime,
    path: PathBuf,
    size: u64,
}

/// Поток записи: строит строку из задачи, пишет в текущий файл, меняет файл и убирает старые.
fn writer(mut rx: mpsc::UnboundedReceiver<Job>, dir: PathBuf, s: Store, c: Arc<Counts>) {
    let mut cur: Option<Open> = None;
    while let Some(job) = rx.blocking_recv() {
        c.queued.fetch_sub(1, Ordering::Relaxed);
        let cf = match cfg(&s) {
            Ok(cf) => cf,
            Err(why) => {
                *c.off.lock().unwrap_or_else(|p| p.into_inner()) = Some(why);
                continue;
            }
        };
        *c.off.lock().unwrap_or_else(|p| p.into_inner()) = None;
        // Сериализация — здесь, не на пути расчёта.
        let Some(text) = job() else { continue };
        let now = SystemTime::now();
        if cur
            .as_ref()
            .is_some_and(|o| now.duration_since(o.started).unwrap_or_default() >= cf.rotate)
            && let Some(o) = cur.take()
        {
            finish(o, &c);
        }
        if cur.is_none() {
            cleanup(&dir, None, &cf, &c);
            match open(&dir, now, cf.level) {
                Ok(o) => cur = Some(o),
                Err(e) => {
                    tracing::error!(%e, "не удалось открыть файл журнала сигналов");
                    continue;
                }
            }
        }
        let Some(o) = cur.as_mut() else { continue };
        if c.used.load(Ordering::Relaxed) > cf.max_bytes {
            cleanup(&dir, Some(&o.path), &cf, &c);
            if c.used.load(Ordering::Relaxed) > cf.max_bytes {
                c.no_space.fetch_add(1, Ordering::Relaxed);
                continue;
            }
        }
        match writeln!(o.enc, "{text}") {
            Ok(()) => {
                c.written.fetch_add(1, Ordering::Relaxed);
            }
            Err(e) => tracing::error!(%e, "ошибка записи журнала сигналов"),
        }
        // Очередь пуста — сжатое на диск (при сбое теряется минимум) и досчёт места.
        if rx.is_empty() {
            let _ = o.enc.flush();
            let now = o
                .enc
                .get_ref()
                .metadata()
                .map(|m| m.len())
                .unwrap_or(o.size);
            c.used
                .fetch_add(now.saturating_sub(o.size), Ordering::Relaxed);
            o.size = now;
        }
    }
    if let Some(o) = cur.take() {
        finish(o, &c);
    }
}

/// Открывает новый файл. Ошибки: нет доступа к папке.
fn open(dir: &Path, now: SystemTime, level: i32) -> std::io::Result<Open> {
    std::fs::create_dir_all(dir)?;
    let ms = now
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis();
    let path = dir.join(format!("{ms}.jsonl.zst"));
    let file = File::create(&path)?;
    Ok(Open {
        enc: zstd::Encoder::new(file, level)?,
        started: now,
        path,
        size: 0,
    })
}

/// Закрывает файл (конец кадра zstd) и досчитывает место. Ошибок нет — сбой в лог.
fn finish(o: Open, c: &Counts) {
    match o.enc.finish() {
        Ok(f) => {
            let now = f.metadata().map(|m| m.len()).unwrap_or(o.size);
            c.used
                .fetch_add(now.saturating_sub(o.size), Ordering::Relaxed);
        }
        Err(e) => tracing::error!(%e, "ошибка закрытия файла журнала сигналов"),
    }
}

/// Уборка: файлы старше срока, затем самые старые, пока занято больше предела; текущий файл не трогается. Занятое
/// место пересчитывается по папке. Ошибок нет — сбой удаления в лог.
fn cleanup(dir: &Path, current: Option<&Path>, cf: &Cfg, c: &Counts) {
    let Ok(it) = std::fs::read_dir(dir) else {
        return;
    };
    let mut files: Vec<(PathBuf, SystemTime, u64)> = it
        .flatten()
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            Some((e.path(), m.modified().ok()?, m.len()))
        })
        .collect();
    files.sort_by_key(|(_, t, _)| *t);
    let mut used: u64 = files.iter().map(|(_, _, n)| *n).sum();
    let now = SystemTime::now();
    for (p, t, n) in &files {
        if current == Some(p.as_path()) {
            continue;
        }
        let old = now.duration_since(*t).unwrap_or_default() > cf.keep;
        if !old && used <= cf.max_bytes {
            continue;
        }
        match std::fs::remove_file(p) {
            Ok(()) => used = used.saturating_sub(*n),
            Err(e) => {
                tracing::error!(%e, path = %p.display(), "не удалось удалить файл журнала сигналов")
            }
        }
    }
    c.used.store(used, Ordering::Relaxed);
}

/// Сумма размеров файлов папки, байт (нет папки — 0).
fn scan(dir: &Path) -> u64 {
    std::fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .filter_map(|e| e.metadata().ok())
                .map(|m| m.len())
                .sum()
        })
        .unwrap_or(0)
}
