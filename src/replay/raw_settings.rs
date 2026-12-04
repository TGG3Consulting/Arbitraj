//! Файл: replay/raw_settings.rs
//! Что делает: настройки бота на момент строки журнала — из КОПИИ базы настроек (таблицы settings и settings_history,
//! storage/db.rs:26-41), открытой только на чтение. Значение на момент t: текущее значение, у которого откатаны все
//! изменения истории позже t (new → old, по убыванию id). Снимок кладётся во временную базу вне данных бота и читается
//! тем же хранилищем (settings/store.rs Store::load) — правила и разбор настроек те же, что у бота.
//! Кто вызывает: replay/raw_run.rs (новый снимок, когда лента переходит момент изменения настроек).
//! От чего зависит: rusqlite, settings/store.rs, storage/db.rs, storage/journal.rs.
//! Настройки: читает все (снимок целиком).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use tokio::sync::broadcast;

use crate::settings::store::Store;
use crate::storage::db::Db;
use crate::storage::journal::Journal;

/// Изменение истории: время (unix мс), имя, область, прежнее значение (None — не было).
struct Change {
    at: i64,
    name: String,
    scope: String,
    old: Option<String>,
}

/// История настроек копии базы.
pub struct Timeline {
    current: BTreeMap<(String, String), String>,
    /// По возрастанию id.
    history: Vec<Change>,
    base: PathBuf,
    made: usize,
}

impl Timeline {
    /// Что делает: читает копию базы только на чтение. Принимает: путь копии. Ошибки: файла нет, нет таблиц, время
    /// изменения не RFC 3339.
    pub fn open(path: &Path) -> Result<Self, String> {
        let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let c = Connection::open_with_flags(path, flags)
            .map_err(|e| format!("{}: {e}", path.display()))?;
        let mut current = BTreeMap::new();
        let mut st = c
            .prepare("SELECT name, scope, value FROM settings")
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        for r in rows {
            let (n, s, v) = r.map_err(|e| e.to_string())?;
            current.insert((n, s), v);
        }
        let mut st = c
            .prepare("SELECT name, scope, old_value, changed_at FROM settings_history ORDER BY id")
            .map_err(|e| e.to_string())?;
        let rows = st
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<String>>(2)?,
                    r.get::<_, String>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut history = vec![];
        for r in rows {
            let (name, scope, old, at) = r.map_err(|e| e.to_string())?;
            let at = chrono::DateTime::parse_from_rfc3339(&at)
                .map_err(|e| format!("settings_history.changed_at «{at}»: {e}"))?
                .timestamp_millis();
            history.push(Change {
                at,
                name,
                scope,
                old,
            });
        }
        let base = std::env::temp_dir().join(format!("arb-raw-replay-{}", std::process::id()));
        Ok(Timeline {
            current,
            history,
            base,
            made: 0,
        })
    }

    /// Что делает: ближайший момент изменения настроек позже t. Принимает: t (мс). Возвращает: момент или None.
    /// Ошибок нет.
    pub fn next_change_after(&self, t: i64) -> Option<i64> {
        self.history.iter().map(|c| c.at).filter(|a| *a > t).min()
    }

    /// Что делает: значения на момент t (откат изменений позже t). Принимает: t. Возвращает: (имя, область) → JSON-текст.
    /// Ошибок нет.
    pub fn values_at(&self, t: i64) -> BTreeMap<(String, String), String> {
        let mut v = self.current.clone();
        for c in self.history.iter().rev().filter(|c| c.at > t) {
            let key = (c.name.clone(), c.scope.clone());
            match &c.old {
                Some(old) => v.insert(key, old.clone()),
                None => v.remove(&key),
            };
        }
        v
    }

    /// Что делает: хранилище настроек на момент t (временная база вне данных бота, тот же Store::load).
    /// Принимает: t. Возвращает: Store. Ошибки: временная база.
    pub async fn store_at(&mut self, t: i64) -> Result<Store, String> {
        self.made += 1;
        let dir = self.base.join(self.made.to_string());
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let db = Db::open(&dir.join("settings.sqlite")).map_err(|e| e.to_string())?;
        let rows: Vec<_> = self.values_at(t).into_iter().collect();
        db.call(move |c| {
            let tx = c.transaction()?;
            for ((n, s), v) in rows {
                tx.execute(
                    "INSERT INTO settings (name, scope, value, updated_at) VALUES (?1, ?2, ?3, '')",
                    rusqlite::params![n, s, v],
                )?;
            }
            tx.commit()
        })
        .await
        .map_err(|e| e.to_string())?;
        let (tx, _) = broadcast::channel(16);
        let (jtx, _) = broadcast::channel(16);
        Store::load(db.clone(), tx, Journal::new(db, jtx))
            .await
            .map_err(|e| e.to_string())
    }
}

impl Drop for Timeline {
    /// Убирает временные базы прогона. Ошибок нет.
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}
