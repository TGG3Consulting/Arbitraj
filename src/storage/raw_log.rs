//! Файл: storage/raw_log.rs
//! Что делает: запись сырых сообщений площадок на диск, сжатие zstd — для разбора, подбора порогов
//! и тестов на реальных данных. Запись идёт в отдельном потоке, рыночные задачи не ждут диск.
//! Файлы: <data-dir>/raw/<площадка>/<время начала, unix мс>.jsonl.zst, одна строка — одно сообщение:
//! {"t": время получения (unix мс), "c": соединение, "m": текст сообщения}.
//! Кто вызывает: адаптеры площадок (venues/*) — на каждое полученное сообщение.
//! От чего зависит: settings (raw.enabled, raw.zstd_level, raw.rotate_s), zstd.
//! Настройки: raw.enabled, raw.zstd_level, raw.rotate_s, raw.queue_max. Не заданы — запись не ведётся
//! (предупреждение в лог процесса один раз).
//! Уборка по сроку raw.keep_days — storage/raw_clean.rs (решение владельца 03.12.2026): поток записи ведёт список
//! открытых сейчас файлов (open_files), уборка их не трогает.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::json;
use tokio::sync::mpsc;

use crate::settings::read::At;
use crate::settings::store::Store;

/// Одна запись.
struct Line {
    venue: String,
    conn: String,
    at_ms: i64,
    text: String,
}

/// Отправитель сырых сообщений. Дешёво клонируется.
#[derive(Clone)]
pub struct RawLog {
    tx: mpsc::UnboundedSender<Line>,
    settings: Store,
    /// Сколько сообщений ждёт записи: очередь ограничена настройкой raw.queue_max.
    queued: Arc<AtomicUsize>,
    /// Сколько сообщений потеряно из-за переполнения очереди (диск не успевает).
    lost: Arc<AtomicU64>,
    /// Папка сырых сообщений: <data-dir>/raw.
    dir: PathBuf,
    /// Файлы, открытые сейчас потоком записи (по одному на площадку): уборка raw_clean.rs их не удаляет.
    open: Arc<Mutex<HashSet<PathBuf>>>,
}

impl RawLog {
    /// Запускает поток записи. Принимает: папку данных и настройки.
    pub fn start(data_dir: PathBuf, settings: Store) -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        let s = settings.clone();
        let queued = Arc::new(AtomicUsize::new(0));
        let q = queued.clone();
        let dir = data_dir.join("raw");
        let open: Arc<Mutex<HashSet<PathBuf>>> = Arc::default();
        let (d, o) = (dir.clone(), open.clone());
        std::thread::Builder::new()
            .name("raw-log".into())
            .spawn(move || writer(rx, d, s, q, o))
            .map_err(|e| tracing::error!(%e, "не удалось запустить запись сырых сообщений"))
            .ok();
        Self {
            tx,
            settings,
            queued,
            lost: Arc::new(AtomicU64::new(0)),
            dir,
            open,
        }
    }

    /// Что делает: папка сырых сообщений и список открытых файлов — для уборки (storage/raw_clean.rs).
    /// Возвращает: (<data-dir>/raw, общий список открытых сейчас файлов). Ошибок нет.
    pub fn files(&self) -> (PathBuf, Arc<Mutex<HashSet<PathBuf>>>) {
        (self.dir.clone(), self.open.clone())
    }

    /// Ставит сообщение в очередь на запись, если raw.enabled = да и очередь меньше raw.queue_max.
    /// Очередь полна — сообщение теряется, считается в счётчике потерь. Ошибок не возвращает.
    pub fn write(&self, venue: &str, conn: &str, text: &str) {
        if !matches!(self.settings.flag("raw.enabled", At::default()), Ok(true)) {
            return;
        }
        let Ok(max) = self.settings.integer("raw.queue_max", At::default()) else {
            return;
        };
        if self.queued.load(Ordering::Relaxed) as u64 >= max {
            let n = self.lost.fetch_add(1, Ordering::Relaxed) + 1;
            if n.is_power_of_two() {
                tracing::warn!(lost = n, "очередь сырых сообщений полна — диск не успевает");
            }
            return;
        }
        self.queued.fetch_add(1, Ordering::Relaxed);
        let line = Line {
            venue: venue.to_string(),
            conn: conn.to_string(),
            at_ms: chrono::Utc::now().timestamp_millis(),
            text: text.to_string(),
        };
        // Поток записи остановился — сообщение теряется, причина уже в логе процесса.
        let _ = self.tx.send(line);
    }
}

/// Открытый файл одной площадки.
struct Open {
    enc: zstd::Encoder<'static, File>,
    started_ms: i64,
    /// Путь файла — ключ в списке открытых.
    path: PathBuf,
}

/// Поток записи: держит по одному файлу на площадку, меняет файл раз в raw.rotate_s.
fn writer(
    mut rx: mpsc::UnboundedReceiver<Line>,
    dir: PathBuf,
    settings: Store,
    queued: Arc<AtomicUsize>,
    open_set: Arc<Mutex<HashSet<PathBuf>>>,
) {
    let mut files: HashMap<String, Open> = HashMap::new();
    let mut warned = false;
    while let Some(line) = rx.blocking_recv() {
        queued.fetch_sub(1, Ordering::Relaxed);
        let rotate_ms = settings
            .integer("raw.rotate_s", At::default())
            .map(|s| s as i64 * 1000);
        let level = settings.integer("raw.zstd_level", At::default());
        let (Ok(rotate_ms), Ok(level)) = (rotate_ms, level) else {
            if !warned {
                tracing::warn!(
                    "сырые сообщения не пишутся: не заданы raw.rotate_s или raw.zstd_level"
                );
                warned = true;
            }
            continue;
        };
        warned = false;
        let expired = files
            .get(&line.venue)
            .is_some_and(|f| line.at_ms - f.started_ms >= rotate_ms);
        if expired && let Some(old) = files.remove(&line.venue) {
            finish(old, &open_set);
        }
        if !files.contains_key(&line.venue) {
            match open(&dir, &line.venue, line.at_ms, level as i32) {
                Ok(f) => {
                    // Файл уже создан на диске: в список открытых — сразу, до первой строки.
                    if let Ok(mut set) = open_set.lock() {
                        set.insert(f.path.clone());
                    }
                    files.insert(line.venue.clone(), f);
                }
                Err(e) => {
                    tracing::error!(%e, venue = %line.venue, "не удалось открыть файл сырых сообщений");
                    continue;
                }
            }
        }
        if let Some(f) = files.get_mut(&line.venue) {
            let row = json!({ "t": line.at_ms, "c": line.conn, "m": line.text });
            if let Err(e) = writeln!(f.enc, "{row}") {
                tracing::error!(%e, "ошибка записи сырого сообщения");
            }
        }
        // Очередь пуста — сбрасываем сжатые данные на диск, чтобы при сбое терялось минимум.
        if rx.is_empty() {
            for f in files.values_mut() {
                let _ = f.enc.flush();
            }
        }
    }
    for (_, f) in files.drain() {
        finish(f, &open_set);
    }
}

/// Открывает новый файл площадки. Ошибки: нет доступа к папке.
fn open(dir: &std::path::Path, venue: &str, at_ms: i64, level: i32) -> std::io::Result<Open> {
    let d = dir.join(venue);
    std::fs::create_dir_all(&d)?;
    let path = d.join(format!("{at_ms}.jsonl.zst"));
    let file = File::create(&path)?;
    Ok(Open {
        enc: zstd::Encoder::new(file, level)?,
        started_ms: at_ms,
        path,
    })
}

/// Закрывает файл (дописывает конец кадра zstd) и убирает его из списка открытых — после закрытия уборка
/// raw_clean.rs может его удалить по сроку. Ошибок нет — в лог процесса.
fn finish(f: Open, open_set: &Mutex<HashSet<PathBuf>>) {
    let path = f.path.clone();
    if let Err(e) = f.enc.finish() {
        tracing::error!(%e, "ошибка закрытия файла сырых сообщений");
    }
    if let Ok(mut set) = open_set.lock() {
        set.remove(&path);
    }
}
