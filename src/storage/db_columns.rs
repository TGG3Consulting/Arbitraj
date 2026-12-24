//! Файл: storage/db_columns.rs
//! Что делает: столбцы, добавленные к таблицам старых баз (вынесено из db.rs решением 622 без изменений): недостающие
//! добавляются при открытии базы. Прежняя сборка на такой базе работает: её запросы новых столбцов не называют.
//! Кто вызывает: storage/db.rs (open).
//! От чего зависит: rusqlite.
//! Настройки: нет.

use rusqlite::Connection;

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
pub(super) fn migrate(conn: &Connection) -> Result<(), rusqlite::Error> {
    for (table, col, ty) in ADDED_COLUMNS {
        let mut st = conn.prepare(&format!("SELECT name FROM pragma_table_info('{table}')"))?;
        let have: Vec<String> = st.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
        if !have.iter().any(|c| c == col) {
            conn.execute_batch(&format!("ALTER TABLE {table} ADD COLUMN {col} {ty};"))?;
        }
    }
    Ok(())
}
