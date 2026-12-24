//! Файл: storage/db.rs
//! Что делает: открывает базу SQLite, создаёт таблицы, даёт безопасный доступ из async-кода.
//! Запросы выполняются в отдельном потоке (spawn_blocking), чтобы не тормозить рыночные задачи.
//! Решение 353: учёт ядра (core_state, daily_result, wallet_queue) — в своём файле ledger.sqlite рядом со своим
//! писателем (storage/ledger_db.rs, доступ — Db::ledger); таблицы в основной базе остаются (схема), код их больше не
//! пишет — при открытии недостающее переносится (storage/ledger_move.rs).
//! Решение 341: очередь записи журнала — одна на базу (Inner.journal); база закрывается — очередь дописывается.
//! Кто вызывает: main.rs (открывает), settings/store.rs, storage/journal.rs, storage/rules.rs; call_sync — тесты;
//! journal_queue / conn_arc — storage/journal.rs, journal_counted.rs; ledger — core/persist.rs, core/daily_*.rs,
//! storage/wallet_queue.rs.
//! От чего зависит: rusqlite, tokio, storage/ledger_db.rs.
//! Миграции: новые столбцы старых таблиц — ADDED_COLUMNS (добавляются при открытии, если их нет).
//! Решение 531: метка новой базы (storage/base_mark.rs) — fresh / new_base / mark_new_base.
//! Настройки: путь к папке данных — аргумент запуска --data-dir (до старта настроек его взять негде).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

use rusqlite::Connection;

use super::journal_queue::Queue;
use super::ledger_db::{self, LedgerDb};
use crate::gateway::rules::Rule;

/// Схема базы. Таблицы создаются, если их нет.
const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS settings (
    name  TEXT NOT NULL,
    scope TEXT NOT NULL,
    value TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (name, scope)
);
CREATE TABLE IF NOT EXISTS settings_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    scope TEXT NOT NULL,
    old_value TEXT,
    new_value TEXT,
    changed_by TEXT NOT NULL,
    changed_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS rules (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    body TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS rules_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    rule_id INTEGER NOT NULL,
    old_body TEXT,
    new_body TEXT,
    changed_by TEXT NOT NULL,
    changed_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS journal (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    at TEXT NOT NULL,
    level TEXT NOT NULL,
    kind TEXT NOT NULL,
    venue TEXT,
    message TEXT NOT NULL,
    data TEXT
);
CREATE TABLE IF NOT EXISTS wallet_queue (
    venue TEXT PRIMARY KEY,
    body  TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS daily_result (
    day  TEXT PRIMARY KEY,
    body TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS core_state (
    kind TEXT NOT NULL,
    id   TEXT NOT NULL,
    body TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (kind, id)
);
CREATE TABLE IF NOT EXISTS episodes (
    id TEXT PRIMARY KEY,
    started_at TEXT NOT NULL,
    body TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS windows (
    id TEXT PRIMARY KEY,
    started_at TEXT NOT NULL,
    ticker TEXT NOT NULL,
    deal INTEGER NOT NULL,
    outcome TEXT,
    body TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS uncapped (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    deal_id TEXT,
    ticker TEXT NOT NULL,
    started_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    body TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS uncapped_started ON uncapped (started_at);
CREATE INDEX IF NOT EXISTS uncapped_deal ON uncapped (deal_id);
CREATE TABLE IF NOT EXISTS venue_state (
    venue TEXT NOT NULL,
    kind  TEXT NOT NULL,
    id    TEXT NOT NULL,
    body  TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (venue, kind, id)
);
CREATE TABLE IF NOT EXISTS dex_wallets (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    secret TEXT NOT NULL,
    executor TEXT,
    queue_key TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dex_wallet_exec (
    wallet TEXT NOT NULL,
    venue TEXT NOT NULL,
    executor TEXT,
    executor_version TEXT,
    executor_wrapped TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (wallet, venue)
);
CREATE TABLE IF NOT EXISTS dex_wallet_flash (
    wallet TEXT NOT NULL,
    venue TEXT NOT NULL,
    borrower TEXT NOT NULL,
    executor TEXT,
    version TEXT,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (wallet, venue)
);
CREATE TABLE IF NOT EXISTS dex_wallet_map (
    row TEXT PRIMARY KEY,
    wallet TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dex_wallet_list (
    row TEXT NOT NULL,
    wallet TEXT NOT NULL,
    ord INTEGER NOT NULL,
    updated_at TEXT NOT NULL,
    PRIMARY KEY (row, wallet)
);
CREATE TABLE IF NOT EXISTS dex_wallet_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS notify_duty_pending (
    incident TEXT PRIMARY KEY,
    body TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS notify_duty_sent (
    incident TEXT NOT NULL,
    chat TEXT NOT NULL,
    PRIMARY KEY (incident, chat)
);
CREATE TABLE IF NOT EXISTS notify_mirror (
    key  TEXT PRIMARY KEY,
    body TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS dex_wallet_history (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    what TEXT NOT NULL,
    target TEXT NOT NULL,
    old_value TEXT,
    new_value TEXT,
    changed_by TEXT NOT NULL,
    changed_at TEXT NOT NULL
);
";

/// Столбцы, добавленные к уже существующим таблицам: (таблица, столбец, тип). Старая база получает их при открытии
/// (ALTER TABLE … ADD COLUMN), новая — так же сразу после CREATE TABLE. Решение 155: журнал — счётчик повторов одной
/// причины (`repeats`) и время последнего повтора (`last_at`); у обычных записей оба NULL. Решение 211 (монета = адрес):
/// адрес контракта монеты (`address`, 0x… в нижнем регистре) у окон и записей «без потолка»; у старых строк NULL.
/// Решение 272: версия исполнителя кошелька (`executor_version`: «v1» / «v2», по коду в сети); NULL — не сверена (= v1).
/// Ревью 272 (А1): адрес обёртки из хранилища исполнителя v2 (`executor_wrapped`, 0x…, читается при сверке); NULL — нет.
/// Решение 622 (К23): публичный адрес кошелька DEX (`address`, 0x…; settings/accounts/edit_address.rs); NULL — не записан.
const ADDED_COLUMNS: &[(&str, &str, &str)] = &[
    ("journal", "repeats", "INTEGER"),
    ("journal", "last_at", "TEXT"),
    ("windows", "address", "TEXT"),
    ("uncapped", "address", "TEXT"),
    ("dex_wallets", "executor_version", "TEXT"),
    ("dex_wallets", "executor_wrapped", "TEXT"),
    ("dex_wallets", "address", "TEXT"),
];

/// Миграция: добавляет недостающие столбцы ADDED_COLUMNS. Принимает: соединение. Ошибки: SQLite.
fn migrate(conn: &Connection) -> Result<(), rusqlite::Error> {
    for (table, col, ty) in ADDED_COLUMNS {
        let mut st = conn.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?;
        let have: Vec<String> = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        if !have.iter().any(|c| c == col) {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {ty};"))?;
        }
    }
    Ok(())
}

/// Ошибка базы.
#[derive(Debug, thiserror::Error)]
pub enum DbError {
    #[error("SQLite: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("Поток базы завершился с ошибкой: {0}")]
    Join(String),
    #[error("Не удалось преобразовать данные: {0}")]
    Json(String),
    #[error("Доступ к базе заблокирован после сбоя другого запроса")]
    Poisoned,
}

/// Общий доступ к базе. Дешёво клонируется.
#[derive(Clone)]
pub struct Db {
    /// Одно Arc на всё (размер Db — один указатель, как до решения 353: Db и Journal лежат по значению во многих
    /// будущих пути сделки, лишние байты там растят стек — CI t158, tests/core_dry_mode.rs).
    inner: Arc<Inner>,
}

/// Снимок правил шлюза (решение 354): отдельный Arc — функции над соединением держат его, а не Db (закрытие базы
/// внутри такой функции ждало бы писателя журнала под замком соединения).
pub(super) type Rules = Arc<RwLock<Option<Vec<Rule>>>>;

/// Содержимое Db: соединение основной базы и учёт ядра.
struct Inner {
    path: PathBuf,
    conn: Arc<Mutex<Connection>>,
    /// Решение 353: учёт ядра — свой файл и свой писатель (storage/ledger_db.rs).
    ledger: LedgerDb,
    /// Решение 497 (W1): состояние кошелька DEX и варианты чаевых — свой файл и свой писатель (storage/wallet_db.rs).
    wallet: super::wallet_db::WalletDb,
    /// Решение 354: снимок правил шлюза (storage/rules.rs); None — ещё не прочитан или не прочитался.
    rules: Rules,
    /// Решение 341: очередь записи журнала этой базы (одна на все журналы базы).
    journal: Arc<Queue>,
    /// Решение 531: файл базы создан этим открытием (до схемы в нём не было таблицы settings).
    fresh: bool,
    /// Решение 531: у базы есть метка новой базы (storage/base_mark.rs).
    new_base: std::sync::atomic::AtomicBool,
}

impl Drop for Inner {
    /// База закрывается (последний клон Db удалён) — очередь журнала дописывается (Queue::shutdown ждёт писателя).
    fn drop(&mut self) {
        self.journal.shutdown();
    }
}

impl Db {
    /// Открывает (или создаёт) файл базы и таблицы.
    /// Принимает: путь к файлу. Ошибки: нет доступа к файлу, повреждённая база.
    pub fn open(path: &Path) -> Result<Self, DbError> {
        let conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA journal_mode=WAL;")?;
        let fresh = !super::base_mark::existed(&conn)?;
        conn.execute_batch(SCHEMA)?;
        conn.execute_batch(super::base_mark::TABLE_SQL)?;
        let new_base = super::base_mark::read(&conn)?.into();
        migrate(&conn)?;
        let ledger = LedgerDb::open(&ledger_db::path_near(path), &conn)?;
        let wallet = super::wallet_db::WalletDb::open(
            &super::wallet_db::path_near(path),
            &ledger_db::path_near(path),
            ledger.clone(),
        )?;
        // Решение 354: снимок правил шлюза — сразу (не прочитались — прочитаются при первом list, с той же ошибкой).
        let rules = Arc::new(RwLock::new(super::rules::read_all(&conn).ok()));
        Ok(Self {
            inner: Arc::new(Inner {
                path: path.to_owned(),
                conn: Arc::new(Mutex::new(conn)),
                ledger,
                wallet,
                rules,
                journal: Arc::default(),
                fresh,
                new_base,
            }),
        })
    }

    /// Что делает: решение 218 — открывает УЖЕ СУЩЕСТВУЮЩУЮ базу бота для внешнего инструмента (src/bin/
    /// uncapped_recompute.rs), без создания таблиц и миграций. exclusive = false — только чтение (бот может работать).
    /// exclusive = true — чтение и запись с исключительной блокировкой файла (PRAGMA locking_mode = EXCLUSIVE и сразу
    /// BEGIN EXCLUSIVE, ожидание 0): база в WAL, и пока бот запущен, его соединение держит разделяемую блокировку — тогда
    /// отказ «база занята»; взятая блокировка держится до закрытия инструмента — бот, запущенный в это время, базу не
    /// откроет (проверено: python sqlite3, два процесса, 07.11.2026).
    /// Принимает: путь, режим. Ошибки: файла нет, база занята (Sqlite Busy), повреждённая база.
    pub fn open_existing(path: &Path, exclusive: bool) -> Result<Self, DbError> {
        use rusqlite::OpenFlags;
        let flags = if exclusive {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI;
        let conn = Connection::open_with_flags(path, flags)?;
        if exclusive {
            conn.busy_timeout(std::time::Duration::ZERO)?;
            conn.execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")?;
        }
        let new_base = super::base_mark::read(&conn)?.into();
        let conn = Arc::new(Mutex::new(conn));
        // Решение 353: файл учёта — тем же режимом (исключительно — бот должен быть остановлен); файла ещё нет (бот
        // новой версии не запускался) — учёт в основной базе, как раньше.
        let lp = ledger_db::path_near(path);
        let ledger = if lp.exists() {
            let lc = Connection::open_with_flags(&lp, flags)?;
            if exclusive {
                lc.busy_timeout(std::time::Duration::ZERO)?;
                lc.execute_batch("PRAGMA locking_mode=EXCLUSIVE; BEGIN EXCLUSIVE; COMMIT;")?;
            }
            LedgerDb::direct(Arc::new(Mutex::new(lc)))
        } else {
            LedgerDb::direct(conn.clone())
        };
        // Решение 497 (W1): файл состояния кошелька — тем же режимом; его нет — чтение из основной базы, как раньше.
        let wp = super::wallet_db::path_near(path);
        let wallet = if wp.exists() {
            let wc = Connection::open_with_flags(&wp, flags)?;
            super::wallet_db::WalletDb::direct(Arc::new(Mutex::new(wc)))
        } else {
            super::wallet_db::WalletDb::direct(conn.clone())
        };
        Ok(Self {
            inner: Arc::new(Inner {
                path: path.to_owned(),
                conn,
                ledger,
                wallet,
                rules: Rules::default(),
                journal: Arc::default(),
                fresh: false,
                new_base,
            }),
        })
    }

    /// Отдельные соединения чтения архива и учёта для фонового отчёта. Ошибки открытия передаются отчёту.
    pub(crate) async fn report_reader(&self) -> Result<Self, DbError> {
        let path = self.inner.path.clone();
        tokio::task::spawn_blocking(move || Self::open_existing(&path, false))
            .await
            .map_err(|e| DbError::Join(e.to_string()))?
    }

    /// Очередь записи журнала базы (решение 341, storage/journal_queue.rs). Ошибок нет.
    pub(super) fn journal_queue(&self) -> &Arc<Queue> {
        &self.inner.journal
    }

    /// Соединение основной базы (для потока-писателя журнала). Ошибок нет.
    pub(super) fn conn_arc(&self) -> &Arc<Mutex<Connection>> {
        &self.inner.conn
    }

    /// Решение 341: ждёт записи всего, что поставлено в очередь журнала до вызова (читатели таблицы journal мимо
    /// Journal::list — core/cash_sent_backfill.rs). Ошибок нет.
    pub async fn journal_flushed(&self) {
        self.inner.journal.flushed().await;
    }

    /// Снимок правил шлюза (решение 354, storage/rules.rs). Ошибок нет.
    pub(super) fn rules_cache(&self) -> &Rules {
        &self.inner.rules
    }

    /// Решение 531: файл базы создан этим открытием (Db::open; у open_existing — нет). Ошибок нет.
    pub fn fresh(&self) -> bool {
        self.inner.fresh
    }

    /// Решение 531: база с меткой новой базы (storage/base_mark.rs); нет — старая база (записи без сети = bsc).
    pub fn new_base(&self) -> bool {
        self.inner
            .new_base
            .load(std::sync::atomic::Ordering::Acquire)
    }

    /// Решение 531: ставит метку новой базы (main.rs — только для файла, созданного сейчас: fresh). Ошибки: SQLite.
    pub fn mark_new_base(&self) -> Result<(), DbError> {
        self.call_sync(|c| super::base_mark::write(c))?;
        self.inner
            .new_base
            .store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }

    /// Учёт ядра (решение 353): запись — своим писателем, чтение — своим соединением. Ошибок нет.
    pub fn ledger(&self) -> &LedgerDb {
        &self.inner.ledger
    }

    /// Решение 497 (Q9): отличительный номер этой открытой базы (адрес общего содержимого) — память журнала
    /// адаптера на базу, а не на процесс (тесты с разными базами не делят её). Ошибок нет.
    pub fn id(&self) -> usize {
        Arc::as_ptr(&self.inner) as usize
    }

    /// Решение 563 (этап 2б): путь файла основной базы — рядом открывается universe.sqlite (storage/universe_db.rs).
    /// Ошибок нет.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Состояние кошелька DEX и варианты чаевых (решение 497, W1): свой файл wallet_state.sqlite. Ошибок нет.
    pub fn wallet(&self) -> &super::wallet_db::WalletDb {
        &self.inner.wallet
    }

    /// Что делает: выполняет функцию с соединением В ТЕКУЩЕМ потоке (замок соединения — тот же, что у call). Только для
    /// своих потоков ОС и spawn_blocking, не для задач tokio.
    /// Принимает: функцию над &mut Connection. Возвращает: её результат. Ошибки: SQLite, замок отравлен.
    pub fn call_sync<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> Result<T, rusqlite::Error>,
    ) -> Result<T, DbError> {
        let mut guard = self.inner.conn.lock().map_err(|_| DbError::Poisoned)?;
        f(&mut guard).map_err(DbError::from)
    }

    /// Выполняет функцию с соединением в отдельном потоке.
    /// Принимает: функцию над &mut Connection. Возвращает: её результат.
    /// Ошибки: ошибка SQLite из функции, сбой потока.
    pub async fn call<T, F>(&self, f: F) -> Result<T, DbError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, rusqlite::Error> + Send + 'static,
    {
        let conn = self.inner.conn.clone();
        tokio::task::spawn_blocking(move || {
            let mut guard = conn.lock().map_err(|_| DbError::Poisoned)?;
            f(&mut guard).map_err(DbError::from)
        })
        .await
        .map_err(|e| DbError::Join(e.to_string()))?
    }
}
