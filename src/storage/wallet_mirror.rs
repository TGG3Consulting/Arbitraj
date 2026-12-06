//! Файл: storage/wallet_mirror.rs
//! Что делает: решение 497 (W1, И6) и аудит code-audit-3C — согласование wallet_state.sqlite с ledger.sqlite для отката
//! на 238606c5:
//! - зеркало (C1, C6): строки wallet_queue и core_state видов wallet_queue_cancels и channel_swap_* (варианты чаевых,
//!   preintent — прежнее место tip_variants/store.rs@238606c5), изменившиеся с прошлого раза, ставятся в ledger.sqlite
//!   в том же формате (без колонки ver); удалённые — удаляются там. Строка помечается зеркалированной только после
//!   успешной записи в ledger; сбой — повтор на следующем задании писателя;
//! - подхват при каждом запуске (C2): строка в ledger.sqlite новее (updated_at больше), чем в wallet_state.sqlite, —
//!   её изменила старая сборка после отката — переносится сюда с версией на 1 больше прежней.
//!   Строка, которой здесь нет, подхватывается, только если изменена позже отметки synced_at (meta; ставится после
//!   каждого прохода зеркала) — иначе это строка, удалённая этой сборкой: она удаляется и из ledger.sqlite (stale).
//!
//! Кто вызывает: storage/wallet_db.rs (open — sync_from; поток писателя — mirror).
//! От чего зависит: storage/ledger_db.rs (write_nowait_then), rusqlite.
//! Настройки: нет.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use rusqlite::{Connection, params};

/// Отметка в meta: время последнего прохода зеркала.
pub const SYNCED: &str = "synced_at";

/// Какие строки core_state зеркалируются и подхватываются.
const CORE_KINDS: &str = "(kind = 'wallet_queue_cancels' OR substr(kind, 1, 13) = 'channel_swap_')";

/// Ключ строки: таблица и id → (тело, время изменения).
pub type Seen = Arc<Mutex<HashMap<Key, Val>>>;

/// Ключ строки: (таблица «q» / «c», вид, id).
pub type Key = (String, String, String);
/// Тело и время изменения.
pub type Val = (String, String);

/// Строки обеих таблиц: ((таблица, вид, id), (тело, время)). Ошибки: SQLite.
fn rows(c: &Connection) -> rusqlite::Result<Vec<(Key, Val)>> {
    let mut out = Vec::new();
    let mut st = c.prepare("SELECT venue, body, updated_at FROM wallet_queue")?;
    for r in st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
        ))
    })? {
        let (v, b, t) = r?;
        out.push((("q".into(), String::new(), v), (b, t)));
    }
    let mut st = c.prepare(&format!(
        "SELECT kind, id, body, updated_at FROM core_state WHERE {CORE_KINDS}"
    ))?;
    for r in st.query_map([], |r| {
        Ok((
            r.get::<_, String>(0)?,
            r.get::<_, String>(1)?,
            r.get::<_, String>(2)?,
            r.get::<_, String>(3)?,
        ))
    })? {
        let (k, i, b, t) = r?;
        out.push((("c".into(), k, i), (b, t)));
    }
    Ok(out)
}

/// Что делает: зеркало изменённых и удалённых строк в ledger.sqlite (см. шапку). Принимает: соединение писателя,
/// память зеркалированного, писатель учёта. Ошибок нет (сбой чтения — лог процесса, догонит следующее задание).
pub fn mirror(c: &Connection, seen: &Seen, ledger: &super::ledger_db::LedgerDb) {
    let now = match rows(c) {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(%e, "wallet_state.sqlite: зеркало не прочитано");
            return;
        }
    };
    let known = seen.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let present: std::collections::HashSet<_> = now.iter().map(|(k, _)| k.clone()).collect();
    for (key, val) in now {
        if known.get(&key) == Some(&val) {
            continue;
        }
        let (s, k2, v2) = (seen.clone(), key.clone(), val.clone());
        let (tab, kind, id) = key;
        let (body, at) = val;
        ledger.write_nowait_then(
            "зеркало состояния кошелька",
            move |l| {
                if tab == "q" {
                    l.execute(
                        "INSERT INTO wallet_queue (venue, body, updated_at) VALUES (?1, ?2, ?3)
                         ON CONFLICT(venue) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at",
                        params![id, body, at],
                    )
                } else {
                    l.execute(
                        "INSERT INTO core_state (kind, id, body, updated_at) VALUES (?1, ?2, ?3, ?4)
                         ON CONFLICT(kind, id) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at",
                        params![kind, id, body, at],
                    )
                }
                .map(|_| ())
            },
            move |ok| {
                if ok {
                    s.lock().unwrap_or_else(|p| p.into_inner()).insert(k2, v2);
                }
            },
        );
    }
    if let Err(e) = c.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![SYNCED, chrono::Utc::now().to_rfc3339()],
    ) {
        tracing::error!(%e, "wallet_state.sqlite: отметка synced_at не записана");
    }
    for key in known.into_keys().filter(|k| !present.contains(k)) {
        let (s, k2) = (seen.clone(), key.clone());
        let (tab, kind, id) = key;
        ledger.write_nowait_then(
            "зеркало состояния кошелька (удаление)",
            move |l| {
                if tab == "q" {
                    l.execute("DELETE FROM wallet_queue WHERE venue = ?1", params![id])
                } else {
                    l.execute(
                        "DELETE FROM core_state WHERE kind = ?1 AND id = ?2",
                        params![kind, id],
                    )
                }
                .map(|_| ())
            },
            move |ok| {
                if ok {
                    s.lock().unwrap_or_else(|p| p.into_inner()).remove(&k2);
                }
            },
        );
    }
}

/// Что делает: подхват при запуске (C2) — строки ledger.sqlite новее своих (или которых здесь нет) переносятся сюда,
/// версия = прежняя + 1. Принимает: ledger.sqlite (только чтение), свой файл. Возвращает: число перенесённых строк.
/// Ошибки: SQLite (откат транзакции).
pub fn sync_from(src: &Connection, w: &mut Connection) -> rusqlite::Result<(usize, Vec<Key>)> {
    use rusqlite::OptionalExtension;
    let synced: Option<String> = w
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![SYNCED],
            |r| r.get(0),
        )
        .optional()?;
    let mine: std::collections::HashSet<_> = rows(w)?.into_iter().map(|(k, _)| k).collect();
    let tx = w.transaction()?;
    let mut n = 0;
    let mut stale = Vec::new();
    for (key, (body, at)) in rows(src)? {
        if !mine.contains(&key) {
            match &synced {
                Some(s) if at > *s => {}
                // Удалена этой сборкой (изменена не позже отметки) — убрать и из ledger.sqlite.
                Some(_) => {
                    stale.push(key);
                    continue;
                }
                // Отметки ещё нет (первый запуск с подхватом) — не трогаем.
                None => continue,
            }
        }
        let (tab, kind, id) = key;
        n += if tab == "q" {
            tx.execute(
                "INSERT INTO wallet_queue (venue, body, updated_at, ver) VALUES (?1, ?2, ?3, 1)
                 ON CONFLICT(venue) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at,
                 ver = wallet_queue.ver + 1 WHERE excluded.updated_at > wallet_queue.updated_at",
                params![id, body, at],
            )?
        } else {
            tx.execute(
                "INSERT INTO core_state (kind, id, body, updated_at, ver) VALUES (?1, ?2, ?3, ?4, 1)
                 ON CONFLICT(kind, id) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at,
                 ver = core_state.ver + 1 WHERE excluded.updated_at > core_state.updated_at",
                params![kind, id, body, at],
            )?
        };
    }
    tx.commit()?;
    Ok((n, stale))
}

/// Удаляет из ledger.sqlite строки, удалённые этой сборкой (sync_from stale). Принимает: писатель учёта, ключи.
/// Ошибок нет (итог — лог писателя учёта).
pub fn prune(ledger: &super::ledger_db::LedgerDb, stale: Vec<Key>) {
    for (tab, kind, id) in stale {
        ledger.write_nowait(
            "зеркало состояния кошелька (удалённые)",
            move |l| {
                if tab == "q" {
                    l.execute("DELETE FROM wallet_queue WHERE venue = ?1", params![id])
                } else {
                    l.execute(
                        "DELETE FROM core_state WHERE kind = ?1 AND id = ?2",
                        params![kind, id],
                    )
                }
                .map(|_| ())
            },
        );
    }
}
