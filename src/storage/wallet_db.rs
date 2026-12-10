//! Файл: storage/wallet_db.rs
//! Что делает: решение 497 (W1, spec-Q-v12 §2.18; Р15.1, Р16, Р17.3–4) — состояние кошелька DEX в ОТДЕЛЬНОМ файле
//! SQLite wallet_state.sqlite рядом с базой и со СВОИМ писателем: свой поток ОС, своя очередь std::sync::mpsc, своё
//! соединение. Основание — решение 353 (storage/ledger_db.rs): писатель WAL один на файл; общий с учётом файл ставил бы
//! запись кошелька в очередь за учётом. Запись НЕ ждётся: submit ставит задание синхронно и сразу возвращается (FIFO
//! одного потока, канал без предела); итог (ок / ошибка SQLite) приходит в обратный вызов задания.
//! Перенос при первом открытии: строки wallet_queue и core_state видов wallet_queue_cancels и channel_swap_* (варианты
//! чаевых — их бронь очереди пишется одной транзакцией с wallet_queue, поэтому один файл) — из ledger.sqlite, один раз,
//! с отметкой в meta нового файла (образец storage/ledger_move.rs). Строки Ryze/PancakeX остаются в ledger.sqlite
//! (синхронны, Р17.3). Запись с ожиданием (write) — местам, которым нужен итог; без ожидания (submit) — остальным.
//! Зеркало для отката (И6): после каждого задания писателя изменённые строки wallet_queue ставятся в ledger.sqlite
//! писателем учёта без ожидания — сборка 238606c5 читает очередь там.
//! Версия (Р16.4): колонка ver; запись — INSERT … ON CONFLICT DO UPDATE … WHERE excluded.ver > ver; счётчик —
//! один на процесс, начало — максимум прочитанного + 1 (монотонен и на каждый ключ).
//! Кто вызывает: storage/db.rs (open, open_existing, wallet), storage/wallet_queue.rs.
//! От чего зависит: rusqlite, std::sync::mpsc, std::thread, tokio (spawn_blocking).
//! Настройки: нет.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};

use super::db::DbError;

/// Имя файла состояния кошелька рядом с основной базой.
pub const WALLET_FILE: &str = "wallet_state.sqlite";
/// Отметка переноса из ledger.sqlite в meta нового файла.
const MOVED: &str = "moved_from_ledger";

/// Схема: те же таблицы, что в ledger.sqlite, с колонкой версии.
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS wallet_queue (
    venue TEXT PRIMARY KEY, body TEXT NOT NULL, updated_at TEXT NOT NULL, ver INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS core_state (
    kind TEXT NOT NULL, id TEXT NOT NULL, body TEXT NOT NULL, updated_at TEXT NOT NULL, ver INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (kind, id)
);
CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);
CREATE INDEX IF NOT EXISTS channel_swap_inline_pending ON core_state(id)
WHERE kind='channel_swap_manifest' AND json_valid(body) AND json_extract(body,'$.inline_pending')=1;
";

/// Задание писателю: функция над соединением; итог — в обратный вызов внутри неё.
type Job = Box<dyn FnOnce(&mut Connection) + Send>;

/// Поток писателя; закрытие — как у ledger_db.rs Writer (канал закрыт, хвост дописан, поток дождан).
struct Writer {
    tx: Option<Sender<Job>>,
    thread: Option<JoinHandle<()>>,
}

impl Drop for Writer {
    /// Последний клон удалён — закрыть канал и дождаться потока (кроме удаления из самого потока). Ошибок нет.
    fn drop(&mut self) {
        drop(self.tx.take());
        if let Some(h) = self.thread.take()
            && h.thread().id() != std::thread::current().id()
        {
            let _ = h.join();
        }
    }
}

/// Состояние кошелька. Дешёво клонируется.
#[derive(Clone)]
pub struct WalletDb {
    writer: Option<Arc<Writer>>,
    read: Arc<Mutex<Connection>>,
    ver: Arc<AtomicU64>,
}

impl WalletDb {
    /// Открывает (создаёт) файл, переносит строки из ledger.sqlite (один раз), запускает писателя. Принимает: путь
    /// файла, путь ledger.sqlite. Ошибки: файл, SQLite, поток не запустился.
    pub fn open(
        path: &Path,
        ledger: &Path,
        mirror: super::ledger_db::LedgerDb,
    ) -> Result<Self, DbError> {
        let mut w = Connection::open(path)?;
        w.execute_batch("PRAGMA journal_mode=WAL;")?;
        w.execute_batch(SCHEMA)?;
        let mut stale = Vec::new();
        if ledger.exists() {
            let src =
                Connection::open_with_flags(ledger, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            move_from(&src, &mut w)?;
            // Аудит 3C C2: при каждом запуске — строки, изменённые старой сборкой после отката (wallet_mirror.rs).
            let (n, s) = super::wallet_mirror::sync_from(&src, &mut w)?;
            if n > 0 {
                tracing::warn!(
                    n,
                    "wallet_state.sqlite: подхвачены строки, изменённые в ledger.sqlite после отката"
                );
            }
            stale = s;
        }
        let ver = max_ver(&w)? + 1;
        let read = Connection::open(path)?;
        read.execute_batch("PRAGMA query_only=ON;")?;
        let (tx, rx) = channel::<Job>();
        let thread = std::thread::Builder::new()
            .name("wallet-db".into())
            .spawn(move || {
                let mut w = w;
                let seen = super::wallet_mirror::Seen::default();
                super::wallet_mirror::prune(&mirror, &seen, stale);
                super::wallet_mirror::mirror(&w, &seen, &mirror);
                while let Ok(job) = rx.recv() {
                    // Паника функции записи ловится внутри задания (submit) — итог-ошибка уходит в done (аудит 3C C5).
                    let run =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job(&mut w)));
                    if run.is_err() {
                        tracing::error!("wallet_state.sqlite: сбой (паника) задания записи");
                    }
                    super::wallet_mirror::mirror(&w, &seen, &mirror);
                }
            })
            .map_err(|e| DbError::Join(e.to_string()))?;
        Ok(Self {
            writer: Some(Arc::new(Writer {
                tx: Some(tx),
                thread: Some(thread),
            })),
            read: Arc::new(Mutex::new(read)),
            ver: Arc::new(AtomicU64::new(ver)),
        })
    }

    /// Прямой режим для внешних инструментов (Db::open_existing): одно соединение, запись — сразу им. Ошибок нет.
    pub fn direct(conn: Arc<Mutex<Connection>>) -> Self {
        Self {
            writer: None,
            read: conn,
            ver: Arc::new(AtomicU64::new(1)),
        }
    }

    /// Следующая версия записи (Р16.4). Ошибок нет.
    pub fn next_ver(&self) -> u64 {
        self.ver.fetch_add(1, Ordering::Relaxed)
    }

    /// Ставит запись в очередь писателя и сразу возвращается (Р15.1). Принимает: функцию записи и обратный вызов
    /// итога (вызывается в потоке писателя после коммита или ошибки). Канал закрыт — итог-ошибка сразу. Ошибок нет.
    pub fn submit<F, D>(&self, f: F, done: D)
    where
        F: FnOnce(&mut Connection) -> rusqlite::Result<()> + Send + 'static,
        D: FnOnce(Result<(), rusqlite::Error>) + Send + 'static,
    {
        let Some(tx) = self.writer.as_ref().and_then(|w| w.tx.as_ref()) else {
            // Прямой режим: запись тем же соединением (инструменты, не бот).
            let r = self
                .read
                .lock()
                .map_err(|_| rusqlite::Error::InvalidQuery)
                .and_then(|mut c| f(&mut c));
            return done(r);
        };
        // Аудит 3C C4/C5: итог доходит до done всегда — и при панике функции, и при завершённом потоке писателя
        // (WalletPersist → ворота и тревога).
        let slot = Arc::new(Mutex::new(Some(done)));
        let back = slot.clone();
        let job: Job = Box::new(move |c| {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(c)))
                .unwrap_or_else(|_| Err(failure("сбой (паника) задания записи")));
            if let Some(d) = slot.lock().unwrap_or_else(|p| p.into_inner()).take() {
                d(r);
            }
        });
        if tx.send(job).is_err() {
            tracing::error!(
                "wallet_state.sqlite: поток писателя завершился — запись не поставлена"
            );
            if let Some(d) = back.lock().unwrap_or_else(|p| p.into_inner()).take() {
                d(Err(failure(
                    "поток писателя завершился — запись не поставлена",
                )));
            }
        }
    }

    /// Запись с ожиданием коммита (места, которым нужен итог: бронь вариантов чаевых с проверкой занятости). Порядок —
    /// общий с submit (один поток). Принимает: функцию. Возвращает: её результат. Ошибки: SQLite, поток завершился.
    pub async fn write<T, F>(&self, f: F) -> Result<T, DbError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, rusqlite::Error> + Send + 'static,
    {
        let Some(tx) = self.writer.as_ref().and_then(|w| w.tx.as_ref()) else {
            return self.read(f).await;
        };
        let (reply, rx) = tokio::sync::oneshot::channel();
        let job: Job = Box::new(move |c| {
            let _ = reply.send(f(c).map_err(DbError::from));
        });
        tx.send(job).map_err(|_| gone())?;
        rx.await.map_err(|_| gone())?
    }

    /// Ждёт, пока писатель выполнит всё поставленное до вызова (чтение после записи в том же процессе видит её).
    /// Ошибок нет: поток завершился — сразу.
    pub async fn flushed(&self) {
        let _ = self.write(|_| Ok(())).await;
    }

    /// Чтение тем же правилом, что ledger_db.rs read (WAL: писателя не ждёт). Ошибки: SQLite, поток, замок.
    pub async fn read<T, F>(&self, f: F) -> Result<T, DbError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, rusqlite::Error> + Send + 'static,
    {
        let conn = self.read.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = conn.lock().map_err(|_| DbError::Poisoned)?;
            f(&mut guard).map_err(DbError::from)
        })
        .await
        .map_err(|e| DbError::Join(e.to_string()))?
    }
}

/// Ошибка SQLite для итога задания, которое не выполнилось не по вине SQLite (паника, поток завершился). Ошибок нет.
fn failure(text: &str) -> rusqlite::Error {
    rusqlite::Error::SqliteFailure(
        rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_ERROR),
        Some(format!("wallet_state.sqlite: {text}")),
    )
}

/// Ошибка «поток писателя состояния кошелька завершился». Ошибок нет.
fn gone() -> DbError {
    DbError::Join(
        "запись состояния кошелька (wallet_state.sqlite) не выполнена: сбой потока записи".into(),
    )
}

/// Наибольшая версия в файле. Ошибки: SQLite.
fn max_ver(c: &Connection) -> rusqlite::Result<u64> {
    let q: i64 = c.query_row(
        "SELECT MAX(ver) FROM (SELECT ver FROM wallet_queue UNION ALL SELECT ver FROM core_state)",
        [],
        |r| r.get::<_, Option<i64>>(0).map(|v| v.unwrap_or(0)),
    )?;
    Ok(q.max(0) as u64)
}

/// Перенос из ledger.sqlite один раз (отметка в meta той же транзакцией): wallet_queue целиком и core_state вида
/// wallet_queue_cancels; только строки, которых в новом файле нет. Ошибки: SQLite (откат, следующий запуск снова).
fn move_from(src: &Connection, w: &mut Connection) -> rusqlite::Result<()> {
    let tx = w.transaction()?;
    let done: Option<String> = tx
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![MOVED],
            |r| r.get(0),
        )
        .optional()?;
    if done.is_some() {
        return Ok(());
    }
    let mut n = 0;
    {
        let mut st = src.prepare("SELECT venue, body, updated_at FROM wallet_queue")?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            n += tx.execute(
                "INSERT INTO wallet_queue (venue, body, updated_at, ver) VALUES (?1, ?2, ?3, 0) ON CONFLICT(venue) DO NOTHING",
                params![r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?],
            )?;
        }
        let mut st = src.prepare(
            "SELECT kind, id, body, updated_at FROM core_state WHERE kind = 'wallet_queue_cancels' OR substr(kind, 1, 13) = 'channel_swap_'",
        )?;
        let mut rows = st.query([])?;
        while let Some(r) = rows.next()? {
            n += tx.execute(
                "INSERT INTO core_state (kind, id, body, updated_at, ver) VALUES (?1, ?2, ?3, ?4, 0) ON CONFLICT(kind, id) DO NOTHING",
                params![r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?],
            )?;
        }
    }
    tx.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)",
        params![MOVED, format!("{} ({n} строк)", Utc::now().to_rfc3339())],
    )?;
    tx.commit()?;
    tracing::info!(
        n,
        "состояние кошелька: перенос из ledger.sqlite в wallet_state.sqlite выполнен"
    );
    Ok(())
}

/// Путь файла рядом с основной базой. Ошибок нет.
pub fn path_near(main: &Path) -> PathBuf {
    main.with_file_name(WALLET_FILE)
}
