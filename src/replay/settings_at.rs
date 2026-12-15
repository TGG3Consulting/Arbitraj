//! Файл: replay/settings_at.rs
//! Что делает: настройки бота на момент решения по истории (таблица settings_history: имя, область, старое и новое
//! значение, changed_at в RFC 3339 — settings/store.rs set_checked). Значения на момент t = текущие значения копии
//! базы, у которых откатаны все изменения позже t (от последнего к первому: значение := old_value; NULL — ключа не
//! было). Хранилище Store (settings/store.rs — те же функции чтения, что у бота) собирается из этих значений во
//! ВРЕМЕННОЙ базе в своей папке (не в папке данных): Store::load читает таблицу settings. Одинаковые наборы откатов —
//! одно хранилище (кэш по списку откатанных id).
//! Ограничение: изменения, сделанные мимо set (если есть), в истории не видны — значение берётся текущее.
//! Кто вызывает: replay/run.rs, replay/db.rs (history).
//! От чего зависит: settings/store.rs, storage/db.rs, storage/journal.rs, rusqlite.
//! Настройки: читает все (как они были на момент).

use std::collections::BTreeMap;
use std::path::PathBuf;

use chrono::{DateTime, Utc};
use rusqlite::{Connection, params};
use tokio::sync::broadcast;

use crate::settings::store::Store;
use crate::storage::db::Db;
use crate::storage::journal::Journal;

/// Строка истории настроек.
#[derive(Debug, Clone)]
pub struct Hist {
    pub id: i64,
    pub name: String,
    pub scope: String,
    pub old: Option<String>,
    pub at: DateTime<Utc>,
}

/// Сырая строка истории: id, имя, область, старое значение, время текстом.
type Raw = (i64, String, String, Option<String>, String);

/// Что делает: история настроек из копии базы (по id). Принимает: соединение. Возвращает: строки истории.
/// Ошибки: текст — SQLite, changed_at не RFC 3339.
pub fn history(c: &Connection) -> Result<Vec<Hist>, String> {
    let sql = "SELECT id, name, scope, old_value, changed_at FROM settings_history ORDER BY id";
    let mut st = c
        .prepare(sql)
        .map_err(|e| format!("settings_history: {e}"))?;
    let rows = st
        .query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get::<_, String>(4)?,
            ))
        })
        .and_then(|it| it.collect::<Result<Vec<Raw>, _>>())
        .map_err(|e| format!("settings_history: {e}"))?;
    rows.into_iter()
        .map(|(id, name, scope, old, at)| {
            let at = DateTime::parse_from_rfc3339(&at)
                .map_err(|e| format!("settings_history {id}: время {at}: {e}"))?
                .with_timezone(&Utc);
            Ok(Hist {
                id,
                name,
                scope,
                old,
                at,
            })
        })
        .collect()
}

/// Настройки на момент (см. шапку).
pub struct SettingsAt {
    db: Db,
    dir: PathBuf,
    now: BTreeMap<(String, String), String>,
    hist: Vec<Hist>,
    cache: BTreeMap<Vec<i64>, Store>,
}

impl SettingsAt {
    /// Что делает: временная база для хранилищ. Принимает: текущие значения (имя, область, значение), историю, папку
    /// для временной базы (будет создана и затем удалена close). Возвращает: SettingsAt. Ошибки: текст — база.
    pub fn new(
        now: Vec<(String, String, String)>,
        hist: Vec<Hist>,
        dir: PathBuf,
    ) -> Result<SettingsAt, String> {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let db = Db::open(&dir.join("settings_at.sqlite"))
            .map_err(|e| format!("временная база: {e}"))?;
        let now = now.into_iter().map(|(n, s, v)| ((n, s), v)).collect();
        Ok(SettingsAt {
            db,
            dir,
            now,
            hist,
            cache: BTreeMap::new(),
        })
    }

    /// Что делает: решение 532 — копия новой базы: временная база получает ту же метку (storage/base_mark.rs), чтобы
    /// настройки читались по правилам новой базы. Принимает: есть ли метка у копии. Возвращает: себя.
    /// Ошибки: текст — временная база.
    pub fn new_base(self, yes: bool) -> Result<SettingsAt, String> {
        if yes {
            self.db
                .mark_new_base()
                .map_err(|e| format!("временная база: {e}"))?;
        }
        Ok(self)
    }

    /// Что делает: старая ли база (записи без сети — bsc, решение 516 п. 9). Ошибок нет.
    pub fn legacy(&self) -> bool {
        !self.db.new_base()
    }

    /// Что делает: хранилище настроек на момент t. Принимает: момент. Возвращает: Store только для чтения по
    /// смыслу (прогон ничего не пишет). Ошибки: текст — временная база.
    pub async fn at(&mut self, t: DateTime<Utc>) -> Result<Store, String> {
        let later: Vec<&Hist> = self.hist.iter().filter(|h| h.at > t).collect();
        let key: Vec<i64> = later.iter().map(|h| h.id).collect();
        if let Some(s) = self.cache.get(&key) {
            return Ok(s.clone());
        }
        let mut vals = self.now.clone();
        for h in later.iter().rev() {
            let k = (h.name.clone(), h.scope.clone());
            match &h.old {
                Some(v) => vals.insert(k, v.clone()),
                None => vals.remove(&k),
            };
        }
        let rows: Vec<((String, String), String)> = vals.into_iter().collect();
        self.db
            .call(move |c| {
                let tx = c.transaction()?;
                tx.execute("DELETE FROM settings", [])?;
                for ((n, s), v) in &rows {
                    tx.execute(
                        "INSERT INTO settings (name, scope, value, updated_at) VALUES (?1, ?2, ?3, '')",
                        params![n, s, v],
                    )?;
                }
                tx.commit()
            })
            .await
            .map_err(|e| format!("временная база: {e}"))?;
        let (changes, _) = broadcast::channel(16);
        let (jtx, _) = broadcast::channel(16);
        let journal = Journal::new(self.db.clone(), jtx);
        let s = Store::load(self.db.clone(), changes, journal)
            .await
            .map_err(|e| format!("настройки на момент: {e}"))?;
        self.cache.insert(key, s.clone());
        Ok(s)
    }

    /// Что делает: удалить временную папку. Ошибок нет (не удалилась — остаётся, путь в шапке прогона).
    pub fn close(self) {
        let dir = self.dir.clone();
        drop(self);
        let _ = std::fs::remove_dir_all(dir);
    }
}
