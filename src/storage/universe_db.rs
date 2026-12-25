//! Файл: storage/universe_db.rs
//! Что делает: решение 563 (этап 2б DEX ↔ DEX; суд по review-2 п. 5.2) — хранилище вселенной пулов в ОТДЕЛЬНОМ файле
//! SQLite `<data-dir>/universe.sqlite` со СВОИМ соединением (не основная база учёта и не её замок): миллионы записей
//! перечисления пар (BSC ≈ 2,8 млн живых пар) не стоят в одной очереди с записями сделок, журнала и настроек основной
//! базы (Db::call — одно соединение под мьютексом). Таблица uni_state (площадка, вид, id → значение текстом) — та же
//! форма, что venue_state; виды — pools/universe_store.rs (uni_pool, uni_last, uni_on, uni_sleep) и universe_unrated.rs
//! (uni_wait).
//! Файл открывается при первом обращении (служба вселенной не запущена — файла нет), один на путь основной базы на
//! процесс; WAL и synchronous = NORMAL: это кэш найденного (теряется хвост последних записей при сбое питания —
//! перечисление продолжит с сохранённого места и перечитает кусок, запись идемпотентна).
//! Старый бинарь файл не открывает; откат безопасен (файл можно удалить — вселенная найдёт пулы заново).
//! Кто вызывает: venues/bsc_dex/pools/{universe_store, universe_unrated}.rs.
//! От чего зависит: storage/db.rs (путь основной базы, DbError), rusqlite.
//! Настройки: нет.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, params};

use super::db::{Db, DbError};

/// Имя файла вселенной рядом с основной базой.
pub const FILE: &str = "universe.sqlite";

const SCHEMA: &str = "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
CREATE TABLE IF NOT EXISTS uni_state (
    venue TEXT NOT NULL, kind TEXT NOT NULL, id TEXT NOT NULL, body TEXT NOT NULL, updated_at TEXT NOT NULL,
    PRIMARY KEY (venue, kind, id)
);";

/// Соединение файла вселенной. Дешёво клонируется.
#[derive(Clone)]
pub struct UniDb(Arc<Mutex<Connection>>);

/// Открытые файлы вселенной по пути (один на путь на процесс).
static OPEN: LazyLock<Mutex<HashMap<PathBuf, UniDb>>> = LazyLock::new(Default::default);

/// Путь файла вселенной рядом с основной базой. Ошибок нет.
pub fn path_near(main: &Path) -> PathBuf {
    main.with_file_name(FILE)
}

/// Файл вселенной базы `db` (открывается при первом вызове). Ошибки: нет доступа к файлу, база повреждена.
pub fn of(db: &Db) -> Result<UniDb, DbError> {
    let path = path_near(db.path());
    let mut open = OPEN.lock().map_err(|_| DbError::Poisoned)?;
    if let Some(u) = open.get(&path) {
        return Ok(u.clone());
    }
    let c = Connection::open(&path)?;
    c.execute_batch(SCHEMA)?;
    let u = UniDb(Arc::new(Mutex::new(c)));
    open.insert(path, u.clone());
    Ok(u)
}

impl UniDb {
    /// Функция над своим соединением в отдельном потоке. Ошибки: SQLite, замок отравлен, сбой потока.
    async fn call<T, F>(&self, f: F) -> Result<T, DbError>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<T, rusqlite::Error> + Send + 'static,
    {
        let conn = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut g = conn.lock().map_err(|_| DbError::Poisoned)?;
            f(&mut g).map_err(DbError::from)
        })
        .await
        .map_err(|e| DbError::Join(e.to_string()))?
    }

    /// Значение (площадка, вид, id). None — не сохранялось. Ошибки: база.
    pub async fn load(&self, venue: &str, kind: &str, id: &str) -> Result<Option<String>, DbError> {
        let (v, k, i) = (venue.to_string(), kind.to_string(), id.to_string());
        self.call(move |c| {
            c.query_row(
                "SELECT body FROM uni_state WHERE venue = ?1 AND kind = ?2 AND id = ?3",
                params![v, k, i],
                |r| r.get(0),
            )
            .optional()
        })
        .await
    }

    /// Значения вида по списку id одним обращением к соединению (этап 2в, review-2c Н2): найденные [(id, значение)].
    /// Ошибки: база.
    pub async fn load_many(&self, venue: &str, kind: &str, ids: Vec<String>) -> Result<Vec<(String, String)>, DbError> {
        let (v, k) = (venue.to_string(), kind.to_string());
        self.call(move |c| {
            let mut st = c.prepare_cached("SELECT body FROM uni_state WHERE venue = ?1 AND kind = ?2 AND id = ?3")?;
            let mut out = Vec::new();
            for id in ids {
                if let Some(b) = st.query_row(params![v, k, id], |r| r.get::<_, String>(0)).optional()? {
                    out.push((id, b));
                }
            }
            Ok(out)
        })
        .await
    }

    /// Несколько значений одного вида одной транзакцией (замена прежних): [(id, значение)]. Ошибки: база.
    pub async fn save_many(&self, venue: &str, kind: &str, rows: Vec<(String, String)>) -> Result<(), DbError> {
        let (v, k) = (venue.to_string(), kind.to_string());
        let at = Utc::now().to_rfc3339();
        self.call(move |c| {
            let tx = c.transaction()?;
            {
                let mut st = tx.prepare_cached(
                    "INSERT INTO uni_state (venue, kind, id, body, updated_at) VALUES (?1, ?2, ?3, ?4, ?5)
                     ON CONFLICT(venue, kind, id) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at",
                )?;
                for (id, body) in rows {
                    st.execute(params![v, k, id, body, at])?;
                }
            }
            tx.commit()
        })
        .await
    }

    /// Значения вида с id больше `after` по порядку, не больше `limit` (решение 616): [(id, значение)]. Ошибки: база.
    pub async fn page(&self, venue: &str, kind: &str, after: &str, limit: usize) -> Result<Vec<(String, String)>, DbError> {
        let (v, k, a) = (venue.to_string(), kind.to_string(), after.to_string());
        let n = i64::try_from(limit).unwrap_or(i64::MAX);
        self.call(move |c| {
            let mut st = c.prepare_cached(
                "SELECT id, body FROM uni_state WHERE venue = ?1 AND kind = ?2 AND id > ?3 ORDER BY id LIMIT ?4",
            )?;
            let rows = st.query_map(params![v, k, a, n], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
        .await
    }

    /// Сколько значений вида, кроме пустых списков «[]» (решение 669). Ошибки: база.
    pub async fn count(&self, venue: &str, kind: &str) -> Result<usize, DbError> {
        let (v, k) = (venue.to_string(), kind.to_string());
        self.call(move |c| {
            let sql = "SELECT COUNT(*) FROM uni_state WHERE venue = ?1 AND kind = ?2 AND body <> '[]'";
            c.query_row(sql, params![v, k], |r| r.get::<_, i64>(0)).map(|n| usize::try_from(n).unwrap_or(0))
        })
        .await
    }

    /// Удаляет значения вида по списку id одной транзакцией (нет — ничего; решение 616). Ошибки: база.
    pub async fn delete_many(&self, venue: &str, kind: &str, ids: Vec<String>) -> Result<(), DbError> {
        let (v, k) = (venue.to_string(), kind.to_string());
        self.call(move |c| {
            let tx = c.transaction()?;
            {
                let mut st = tx.prepare_cached("DELETE FROM uni_state WHERE venue = ?1 AND kind = ?2 AND id = ?3")?;
                for id in ids {
                    st.execute(params![v, k, id])?;
                }
            }
            tx.commit()
        })
        .await
    }

    /// Значения вида, у которых id начинается с `prefix`: [(id, значение)]. Ошибки: база.
    pub async fn list(&self, venue: &str, kind: &str, prefix: &str) -> Result<Vec<(String, String)>, DbError> {
        let (v, k, p) = (venue.to_string(), kind.to_string(), prefix.to_string());
        self.call(move |c| {
            // substr, а не LIKE: в id бывают «_» и «%» (как venue_state.rs).
            let mut st = c.prepare(
                "SELECT id, body FROM uni_state WHERE venue = ?1 AND kind = ?2 AND substr(id, 1, length(?3)) = ?3",
            )?;
            let rows = st.query_map(params![v, k, p], |r| Ok((r.get(0)?, r.get(1)?)))?;
            rows.collect()
        })
        .await
    }
}
