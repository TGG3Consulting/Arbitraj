//! Файл: storage/raw_log.rs
//! Что делает: запись сырых сообщений площадок на диск, сжатие zstd — для разбора, подбора порогов
//! и тестов на реальных данных. Запись идёт в отдельном потоке, рыночные задачи не ждут диск.
//! Файлы: <data-dir>/raw/<площадка>/<время начала, unix мс>.jsonl.zst, одна строка — одно сообщение:
//! {"t": время получения (unix мс), "c": соединение, "m": текст сообщения}.
//! Этап 2 полного цикла (решение владельца 03.12.2026): ответы узла по HTTP (write_node) — тем же потоком, строка
//! {"t", "c": узел/канал, "k": "node_rpc", "q": тело запроса JSON-RPC (метод, параметры, блок в параметрах),
//! "r": ответ узла как есть (JSON; не JSON — строкой "m")}. Тело ответа передаётся владением (без копии), разбор и
//! сжатие — в потоке записи. Постановка — без ожидания: очередь полна — запись теряется, сделка не ждёт.
//! Потери — по площадке и виду ("msg" — сообщения площадок, "node_rpc" — ответы узла); время постановки ответа узла
//! в очередь (максимум, среднее) — для замера, что запись не задерживает путь сделки. Видно: GET /api/raw-log →
//! экран «Журнал» (ui/src/components/RawLogState.svelte).
//! Кто вызывает: адаптеры площадок (venues/*) — на каждое полученное сообщение; venues/bsc_dex/node/rpc_rec.rs —
//! ответы узла; main.rs — install (снимок счётчиков для api/raw_log.rs).
//! От чего зависит: settings (raw.enabled, raw.zstd_level, raw.rotate_s), zstd.
//! Настройки: raw.enabled, raw.zstd_level, raw.rotate_s, raw.queue_max. Не заданы — запись не ведётся
//! (предупреждение в лог процесса один раз). Ответы узла включает raw.node_rpc (по площадке; проверяет rpc_rec.rs),
//! raw.enabled для них не нужен; raw.queue_max, raw.rotate_s, raw.zstd_level — общие.
//! Уборка по сроку raw.keep_days — storage/raw_clean.rs (решение владельца 03.12.2026): поток записи ведёт список
//! открытых сейчас файлов (open_files), уборка их не трогает.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use serde_json::json;
use tokio::sync::mpsc;

use crate::settings::read::At;
use crate::settings::store::Store;

/// Вид записи для счётчика потерь: сообщения площадок.
pub const KIND_MSG: &str = "msg";
/// Вид записи для счётчика потерь: ответы узла по HTTP (этап 2 полного цикла).
pub const KIND_NODE: &str = "node_rpc";

/// Содержимое записи.
enum Body {
    /// Сообщение площадки как есть.
    Text(String),
    /// Ответ узла: тело запроса и ответ как есть (разбирается в потоке записи).
    Node {
        req: serde_json::Value,
        resp: String,
    },
}

/// Одна запись.
struct Line {
    venue: String,
    conn: String,
    at_ms: i64,
    body: Body,
}

/// Счётчики записи: потери по (площадка, вид), время постановки ответа узла в очередь.
#[derive(Default)]
struct Stats {
    lost: Mutex<BTreeMap<(String, &'static str), u64>>,
    /// Постановка ответа узла: число, сумма и максимум, наносекунды.
    enq_n: AtomicU64,
    enq_sum_ns: AtomicU64,
    enq_max_ns: AtomicU64,
}

/// Снимок процесса для интерфейса (main.rs install). Не установлен — счётчиков нет.
static GLOBAL: OnceLock<RawLog> = OnceLock::new();

/// Отправитель сырых сообщений. Дешёво клонируется.
#[derive(Clone)]
pub struct RawLog {
    tx: mpsc::UnboundedSender<Line>,
    settings: Store,
    /// Сколько сообщений ждёт записи: очередь ограничена настройкой raw.queue_max.
    queued: Arc<AtomicUsize>,
    /// Сколько сообщений потеряно из-за переполнения очереди (диск не успевает), всего.
    lost: Arc<AtomicU64>,
    /// Папка сырых сообщений: <data-dir>/raw.
    dir: PathBuf,
    /// Файлы, открытые сейчас потоком записи (по одному на площадку): уборка raw_clean.rs их не удаляет.
    open: Arc<Mutex<HashSet<PathBuf>>>,
    /// Потери по площадке и виду, время постановки.
    stats: Arc<Stats>,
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
            stats: Arc::new(Stats::default()),
        }
    }

    /// Что делает: папка сырых сообщений и список открытых файлов — для уборки (storage/raw_clean.rs).
    /// Возвращает: (<data-dir>/raw, общий список открытых сейчас файлов). Ошибок нет.
    pub fn files(&self) -> (PathBuf, Arc<Mutex<HashSet<PathBuf>>>) {
        (self.dir.clone(), self.open.clone())
    }

    /// Журнал без потока записи: очередь только копится (никто её не разбирает). Для проверки на структуре, что
    /// переполнение очереди — потеря записи без ожидания (tests/raw_log_node_queue.rs); в работе не используется.
    /// Принимает: настройки. Ошибок нет.
    pub fn without_writer(settings: Store) -> Self {
        let (tx, _rx) = mpsc::unbounded_channel();
        Self {
            tx,
            settings,
            queued: Arc::new(AtomicUsize::new(0)),
            lost: Arc::new(AtomicU64::new(0)),
            dir: PathBuf::new(),
            open: Arc::default(),
            stats: Arc::new(Stats::default()),
        }
    }

    /// Делает этот журнал источником счётчиков для интерфейса (GET /api/raw-log). Вызывает main.rs один раз.
    /// Ошибок нет (повторный вызов ничего не меняет).
    pub fn install(&self) {
        let _ = GLOBAL.set(self.clone());
    }

    /// Счётчики журнала процесса: в очереди, потери [{venue, kind, lost}], постановка ответа узла (число, среднее и
    /// максимум, мкс). None — журнал не установлен (тесты). Ошибок нет.
    pub fn snapshot() -> Option<serde_json::Value> {
        GLOBAL.get().map(RawLog::stats_json)
    }

    /// Счётчики этого журнала (как snapshot). Ошибок нет.
    pub fn stats_json(&self) -> serde_json::Value {
        let lost: Vec<_> = self
            .stats
            .lost
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .iter()
            .map(|((v, k), n)| json!({ "venue": v, "kind": k, "lost": n }))
            .collect();
        let n = self.stats.enq_n.load(Ordering::Relaxed);
        let sum = self.stats.enq_sum_ns.load(Ordering::Relaxed);
        json!({
            "queued": self.queued.load(Ordering::Relaxed),
            "lost": lost,
            "node_enqueue": {
                "count": n,
                "avg_us": sum.checked_div(n).unwrap_or(0) as f64 / 1000.0,
                "max_us": self.stats.enq_max_ns.load(Ordering::Relaxed) as f64 / 1000.0,
            },
        })
    }

    /// Потери одной площадки и вида. Ошибок нет.
    pub fn lost_of(&self, venue: &str, kind: &'static str) -> u64 {
        self.stats
            .lost
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get(&(venue.to_string(), kind))
            .copied()
            .unwrap_or(0)
    }

    /// Очередь полна (raw.queue_max не задана — тоже «не ставить»)? Если да — потеря засчитана площадке и виду.
    /// Возвращает: Some(потерь этой площадки и вида) — запись не ставится; None — можно ставить. Ошибок нет.
    fn full(&self, venue: &str, kind: &'static str) -> Option<u64> {
        let max = self.settings.integer("raw.queue_max", At::default()).ok()?;
        if (self.queued.load(Ordering::Relaxed) as u64) < max {
            return None;
        }
        let total = self.lost.fetch_add(1, Ordering::Relaxed) + 1;
        if total.is_power_of_two() {
            tracing::warn!(
                lost = total,
                venue,
                kind,
                "очередь сырых сообщений полна — диск не успевает"
            );
        }
        let mut m = self.stats.lost.lock().unwrap_or_else(|p| p.into_inner());
        let n = m.entry((venue.to_string(), kind)).or_insert(0);
        *n += 1;
        Some(*n)
    }

    /// Ставит ответ узла в очередь без ожидания (этап 2 полного цикла). Включение (raw.node_rpc) проверяет
    /// вызывающий. Принимает: площадку, узел/канал, тело запроса, ответ (владением — без копии).
    /// Возвращает: Some(потерь этой площадки по ответам узла) — очередь полна, запись потеряна; None — поставлена или
    /// raw.queue_max не задана (тогда не пишется). Ошибок нет.
    pub fn write_node(
        &self,
        venue: &str,
        conn: &str,
        req: serde_json::Value,
        resp: String,
    ) -> Option<u64> {
        let started = std::time::Instant::now();
        if self
            .settings
            .integer("raw.queue_max", At::default())
            .is_err()
        {
            return None;
        }
        if let Some(n) = self.full(venue, KIND_NODE) {
            return Some(n);
        }
        self.queued.fetch_add(1, Ordering::Relaxed);
        let line = Line {
            venue: venue.to_string(),
            conn: conn.to_string(),
            at_ms: chrono::Utc::now().timestamp_millis(),
            body: Body::Node { req, resp },
        };
        // Поток записи остановился — запись теряется, причина уже в логе процесса.
        let _ = self.tx.send(line);
        let ns = started.elapsed().as_nanos() as u64;
        self.stats.enq_n.fetch_add(1, Ordering::Relaxed);
        self.stats.enq_sum_ns.fetch_add(ns, Ordering::Relaxed);
        self.stats.enq_max_ns.fetch_max(ns, Ordering::Relaxed);
        None
    }

    /// Ставит сообщение в очередь на запись, если raw.enabled = да и очередь меньше raw.queue_max.
    /// Очередь полна — сообщение теряется, считается в счётчике потерь. Ошибок не возвращает.
    pub fn write(&self, venue: &str, conn: &str, text: &str) {
        if !matches!(self.settings.flag("raw.enabled", At::default()), Ok(true)) {
            return;
        }
        if self
            .settings
            .integer("raw.queue_max", At::default())
            .is_err()
            || self.full(venue, KIND_MSG).is_some()
        {
            return;
        }
        self.queued.fetch_add(1, Ordering::Relaxed);
        let line = Line {
            venue: venue.to_string(),
            conn: conn.to_string(),
            at_ms: chrono::Utc::now().timestamp_millis(),
            body: Body::Text(text.to_string()),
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
            let row = match line.body {
                Body::Text(m) => json!({ "t": line.at_ms, "c": line.conn, "m": m }).to_string(),
                // Ответ узла — JSON как есть, вставкой текста (без разбора в значения); не JSON — строкой "m".
                Body::Node { req, resp } => {
                    let head = format!(
                        "{{\"t\":{},\"c\":{},\"k\":\"{KIND_NODE}\",\"q\":{req}",
                        line.at_ms,
                        serde_json::Value::String(line.conn)
                    );
                    // Перевод строки внутри ответа сломал бы формат «строка — запись» — такой ответ строкой "m".
                    if !resp.contains('\n')
                        && serde_json::from_str::<&serde_json::value::RawValue>(&resp).is_ok()
                    {
                        format!("{head},\"r\":{resp}}}")
                    } else {
                        format!("{head},\"m\":{}}}", serde_json::Value::String(resp))
                    }
                }
            };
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
