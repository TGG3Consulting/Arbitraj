//! Файл: storage/base_mark.rs
//! Что делает: метка новой базы (решение 517 п. 3; решение 531 — шаг 6 плана сетей). База, созданную процессом этой
//! версии (файла базы не было: до создания схемы в нём нет таблицы settings), получает строку base_meta «nets_base»
//! с временем создания; старая база (живая база BSC) метки не имеет никогда.
//! Зачем: старая база — записи без сети принадлежат bsc (решение 516 п. 9): её площадка записей без сети bsc_dex всегда
//! в процессе, dex.default_chain = bsc; новая — состав процесса и сеть по умолчанию только из настроек, ни одна сеть
//! не особенная (venues/bsc_dex/dex_venues.rs, settings/store.rs legacy_base).
//! Метку ставит только процесс при создании файла (main.rs → Db::mark_new_base). Тесты и утилиты, открывающие базу
//! Db::open без метки, получают «старую» базу — поведение как до решения 531.
//! Кто вызывает: storage/db.rs (open, open_existing, mark_new_base).
//! От чего зависит: rusqlite.
//! Настройки: нет.

use rusqlite::{Connection, OptionalExtension, params};

/// Таблица меток базы (ключ → значение). Создаётся при открытии базы на запись (старая база получает пустую таблицу).
pub const TABLE_SQL: &str =
    "CREATE TABLE IF NOT EXISTS base_meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);";

/// Ключ метки новой базы.
const KEY: &str = "nets_base";

/// Что делает: есть ли в файле таблица settings (до создания схемы: нет — файл базы новый). Принимает: соединение.
/// Ошибки: SQLite.
pub fn existed(conn: &Connection) -> rusqlite::Result<bool> {
    table(conn, "settings")
}

/// Что делает: есть ли метка новой базы. Таблицы base_meta нет (база только для чтения старой версии) — метки нет.
/// Принимает: соединение. Ошибки: SQLite.
pub fn read(conn: &Connection) -> rusqlite::Result<bool> {
    if !table(conn, "base_meta")? {
        return Ok(false);
    }
    conn.query_row(
        "SELECT 1 FROM base_meta WHERE key = ?1",
        params![KEY],
        |_| Ok(()),
    )
    .optional()
    .map(|r| r.is_some())
}

/// Что делает: записывает метку новой базы (время создания, RFC 3339); повтор — без изменений. Принимает: соединение.
/// Ошибки: SQLite.
pub fn write(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR IGNORE INTO base_meta (key, value) VALUES (?1, ?2)",
        params![KEY, chrono::Utc::now().to_rfc3339()],
    )
    .map(|_| ())
}

/// Есть ли таблица с этим именем. Ошибки: SQLite.
fn table(conn: &Connection, name: &str) -> rusqlite::Result<bool> {
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![name],
        |_| Ok(()),
    )
    .optional()
    .map(|r| r.is_some())
}
