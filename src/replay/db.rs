//! Файл: replay/db.rs
//! Что делает: чтение КОПИЙ баз бота только на чтение (SQLITE_OPEN_READ_ONLY — как storage/ledger_db.rs
//! open_file_read_only; Db::open не используется: он создаёт таблицы и берёт ledger.sqlite рядом). Из arb.sqlite —
//! сводки эпизодов и окон, записанные расчёты журнала (core.candidate и core.candidate_rejected: data = Calc), текущие
//! настройки и история настроек; из ledger.sqlite — планы сделок (core_state kind='deal', Deal.plan = Calc).
//! Кто вызывает: replay/run.rs.
//! От чего зависит: rusqlite, core/episode.rs (EpisodeInfo), core/window.rs (WindowInfo), core/deal.rs,
//! core/uncapped_recompute.rs (decided_at), replay/calcs.rs, replay/settings_at.rs (Hist).
//! Настройки: нет.

use std::path::Path;

use rusqlite::{Connection, OpenFlags};

use crate::core::deal::Deal;
use crate::core::episode::EpisodeInfo;
use crate::core::window::WindowInfo;

use super::calcs::{CalcRec, from_deal, from_journal};
use super::settings_at::Hist;

/// Всё, что прогону нужно из баз.
pub struct Data {
    pub episodes: Vec<EpisodeInfo>,
    pub windows: Vec<WindowInfo>,
    /// Записанные расчёты (Calc), по времени.
    pub calcs: Vec<CalcRec>,
    /// Текущие настройки: имя, область, значение (текст JSON).
    pub settings: Vec<(String, String, String)>,
    pub history: Vec<Hist>,
    /// Строки, которые не прочитались (вид и id), — для отчёта прогона.
    pub skipped: Vec<String>,
    /// Решение 532: у копии arb.sqlite метка новой базы (storage/base_mark.rs) — записи без сети не BSC.
    pub new_base: bool,
}

/// Что делает: открыть файл SQLite только на чтение и проверить, что в нём есть таблица. Принимает: путь, имя
/// таблицы. Возвращает: соединение. Ошибки: текст — файла нет, не SQLite, таблицы нет.
pub fn open_ro(path: &Path, table: &str) -> Result<Connection, String> {
    let err = |e: rusqlite::Error| format!("{}: {e}", path.display());
    if !path.is_file() {
        return Err(format!("файла {} нет", path.display()));
    }
    let c = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(err)?;
    let n: i64 = c
        .query_row(
            "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
            [table],
            |r| r.get(0),
        )
        .map_err(err)?;
    if n == 0 {
        return Err(format!("в {} нет таблицы {table}", path.display()));
    }
    Ok(c)
}

/// Что делает: строки «id, текст» запроса. Принимает: соединение, запрос. Возвращает: строки по порядку запроса.
/// Ошибки: текст SQLite.
fn pairs(c: &Connection, sql: &str) -> Result<Vec<(String, String)>, String> {
    let mut st = c.prepare(sql).map_err(|e| format!("{sql}: {e}"))?;
    let it = st
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))
        .map_err(|e| format!("{sql}: {e}"))?;
    it.collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{sql}: {e}"))
}

/// Что делает: всё нужное из двух копий баз (см. шапку). Принимает: соединения arb.sqlite и ledger.sqlite.
/// Возвращает: Data (расчёты отсортированы по времени и источнику). Ошибки: текст SQLite.
pub fn load(arb: &Connection, ledger: &Connection) -> Result<Data, String> {
    let mut skipped = vec![];
    let mut episodes = vec![];
    for (id, body) in pairs(arb, "SELECT id, body FROM episodes ORDER BY id")? {
        match serde_json::from_str::<EpisodeInfo>(&body) {
            Ok(e) => episodes.push(e),
            Err(e) => skipped.push(format!("эпизод {id}: {e}")),
        }
    }
    let mut windows = vec![];
    for (id, body) in pairs(arb, "SELECT id, body FROM windows ORDER BY id")? {
        match serde_json::from_str::<WindowInfo>(&body) {
            Ok(w) => windows.push(w),
            Err(e) => skipped.push(format!("окно {id}: {e}")),
        }
    }
    let mut calcs = vec![];
    let sql = "SELECT CAST(id AS TEXT), data FROM journal WHERE kind IN ('core.candidate', \
               'core.candidate_rejected') AND data IS NOT NULL ORDER BY id";
    for (id, data) in pairs(arb, sql)? {
        // Отказ без расчёта (data = только signal_note) — не Calc, пропускается молча: входа в нём нет.
        if let Some(c) = from_journal(&id, &data) {
            calcs.push(c);
        }
    }
    let sql = "SELECT id, body FROM core_state WHERE kind='deal' ORDER BY id";
    for (id, body) in pairs(ledger, sql)? {
        match serde_json::from_str::<Deal>(&body) {
            Ok(d) => calcs.extend(from_deal(&d)),
            Err(e) => skipped.push(format!("сделка {id}: {e}")),
        }
    }
    calcs.sort_by(|a, b| (a.at, &a.src).cmp(&(b.at, &b.src)));
    let mut st = arb
        .prepare("SELECT name, scope, value FROM settings ORDER BY name, scope")
        .map_err(|e| format!("settings: {e}"))?;
    let settings = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .and_then(|it| it.collect::<Result<Vec<_>, _>>())
        .map_err(|e| format!("settings: {e}"))?;
    let history = super::settings_at::history(arb)?;
    let new_base = crate::storage::base_mark::read(arb).map_err(|e| format!("base_meta: {e}"))?;
    Ok(Data {
        episodes,
        windows,
        calcs,
        settings,
        history,
        skipped,
        new_base,
    })
}
