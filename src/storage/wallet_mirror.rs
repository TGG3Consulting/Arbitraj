//! Файл: storage/wallet_mirror.rs
//! Что делает: решение 497 (W1, И6), аудиты code-audit-3C и code-audit-4 — согласование wallet_state.sqlite с
//! ledger.sqlite для отката на 238606c5:
//! - зеркало (C1, C6, N5): строки wallet_queue и core_state видов wallet_queue_cancels и channel_swap_* (варианты
//!   чаевых, preintent — прежнее место tip_variants/store.rs@238606c5) ставятся в ledger.sqlite в том же формате (без
//!   колонки ver). Строка помечается зеркалированной только после успешной записи; сбой — повтор на следующем задании.
//!   Удаление ставится и для строки, чья запись ещё в пути; до подтверждения удаления в meta держится надгробие
//!   (del:<таблица>:<вид>:<id>), чтобы после остановки было видно, что строку удалила эта сборка;
//! - подхват при каждом запуске (C2, N2, N6): время изменения сравнивается разобранным (chrono), а не строкой;
//!   строка ledger.sqlite новее своей — переносится (версия + 1); строки нет у себя: есть надгробие — удаляется из
//!   ledger.sqlite (удалила эта сборка; только если надгробие новее строки — W1; надгробие снимается после выполненного
//!   удаления — W2), нет надгробия или строка новее надгробия — переносится (создала старая сборка, в том числе *_rejected
//!   с копией старого времени); строка есть у себя, а в ledger.sqlite нет и у себя она не новее отметки synced_at —
//!   и эта сборка её туда записала (отметка ok:<ключ> с тем же временем) — её удалила старая сборка: удаляется у себя.
//!
//! Кто вызывает: storage/wallet_db.rs (open — sync_from; поток писателя — mirror).
//! От чего зависит: storage/ledger_db.rs (write_nowait, write_nowait_then), rusqlite, chrono.
//! Настройки: нет.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use chrono::{DateTime, Utc};
use rusqlite::{Connection, OptionalExtension, params};

/// Отметка в meta: время последнего прохода зеркала.
pub const SYNCED: &str = "synced_at";

/// Какие строки core_state зеркалируются и подхватываются.
const CORE_KINDS: &str = "(kind = 'wallet_queue_cancels' OR substr(kind, 1, 13) = 'channel_swap_')";

/// Ключ строки: (таблица «q» / «c», вид, id).
pub type Key = (String, String, String);
/// Тело и время изменения.
pub type Val = (String, String);

/// Память зеркала: подтверждённые записи, записи в пути, подтверждённые удаления (надгробия к снятию).
#[derive(Default)]
pub struct State {
    done: HashMap<Key, Val>,
    inflight: HashSet<Key>,
    buried: Vec<Key>,
    /// Подтверждённые записи (ключ, время изменения) — к отметке ok:<ключ> в meta.
    confirmed: Vec<(Key, String)>,
}

/// Общая память зеркала.
pub type Seen = Arc<Mutex<State>>;

/// Ключ надгробия в meta. Ошибок нет.
fn tomb(k: &Key) -> String {
    format!("del:{}:{}:{}", k.0, k.1, k.2)
}

/// Ключ отметки «записано в ledger.sqlite с этим временем» в meta. Ошибок нет.
fn okey(k: &Key) -> String {
    format!("ok:{}:{}:{}", k.0, k.1, k.2)
}

/// Время изменения числом (N6): разобранный RFC 3339 (и «…Z», и «…+00:00»); не разбирается — None. Ошибок нет.
fn at(s: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(s)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Строки обеих таблиц. Ошибки: SQLite.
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

/// Запись строки (upsert) в соединение старого формата (без ver). Ошибки: SQLite.
fn put_old(l: &Connection, (tab, kind, id): &Key, (body, at): &Val) -> rusqlite::Result<()> {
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
}

/// Удаление строки. Ошибки: SQLite.
fn del(l: &Connection, (tab, kind, id): &Key) -> rusqlite::Result<()> {
    if tab == "q" {
        l.execute("DELETE FROM wallet_queue WHERE venue = ?1", params![id])
    } else {
        l.execute(
            "DELETE FROM core_state WHERE kind = ?1 AND id = ?2",
            params![kind, id],
        )
    }
    .map(|_| ())
}

/// Что делает: зеркало изменённых и удалённых строк в ledger.sqlite (см. шапку). Принимает: соединение писателя,
/// память зеркала, писатель учёта. Ошибок нет (сбой чтения — лог процесса, догонит следующее задание).
pub fn mirror(c: &Connection, seen: &Seen, ledger: &super::ledger_db::LedgerDb) {
    let now = match rows(c) {
        Ok(r) => r,
        Err(e) => {
            tracing::error!(%e, "wallet_state.sqlite: зеркало не прочитано");
            return;
        }
    };
    let (known, inflight, buried, confirmed) = {
        let mut st = seen.lock().unwrap_or_else(|p| p.into_inner());
        (
            st.done.clone(),
            st.inflight.clone(),
            std::mem::take(&mut st.buried),
            std::mem::take(&mut st.confirmed),
        )
    };
    for k in buried {
        if let Err(e) = c.execute(
            "DELETE FROM meta WHERE key IN (?1, ?2)",
            params![tomb(&k), okey(&k)],
        ) {
            tracing::error!(%e, "wallet_state.sqlite: надгробие не снято");
        }
    }
    for (k, t) in confirmed {
        if let Err(e) = c.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![okey(&k), t],
        ) {
            tracing::error!(%e, "wallet_state.sqlite: отметка зеркала не записана");
        }
    }
    let present: HashSet<Key> = now.iter().map(|(k, _)| k.clone()).collect();
    for (key, val) in now {
        if known.get(&key) == Some(&val) {
            continue;
        }
        seen.lock()
            .unwrap_or_else(|p| p.into_inner())
            .inflight
            .insert(key.clone());
        let (s, k2, v2) = (seen.clone(), key.clone(), val.clone());
        ledger.write_nowait_then(
            "зеркало состояния кошелька",
            move |l| put_old(l, &key, &val),
            move |ok| {
                let mut st = s.lock().unwrap_or_else(|p| p.into_inner());
                if ok {
                    st.confirmed.push((k2.clone(), v2.1.clone()));
                    st.done.insert(k2.clone(), v2);
                }
                st.inflight.remove(&k2);
            },
        );
    }
    if let Err(e) = c.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![SYNCED, Utc::now().to_rfc3339()],
    ) {
        tracing::error!(%e, "wallet_state.sqlite: отметка synced_at не записана");
    }
    // N5: удаление — и для строк, чья запись ещё в пути.
    let gone: HashSet<Key> = known
        .into_keys()
        .chain(inflight)
        .filter(|k| !present.contains(k))
        .collect();
    for key in gone {
        if let Err(e) = c.execute(
            "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO NOTHING",
            params![tomb(&key), Utc::now().to_rfc3339()],
        ) {
            tracing::error!(%e, "wallet_state.sqlite: надгробие не записано");
        }
        let (s, k2) = (seen.clone(), key.clone());
        ledger.write_nowait_then(
            "зеркало состояния кошелька (удаление)",
            move |l| del(l, &key),
            move |ok| {
                let mut st = s.lock().unwrap_or_else(|p| p.into_inner());
                if ok {
                    st.done.remove(&k2);
                    st.inflight.remove(&k2);
                    st.buried.push(k2);
                }
            },
        );
    }
}

/// Что делает: подхват при запуске (см. шапку: C2, N2, N6). Принимает: ledger.sqlite (только чтение), свой файл.
/// Возвращает: (перенесено или удалено у себя, ключи к удалению из ledger.sqlite). Ошибки: SQLite (откат транзакции).
pub fn sync_from(src: &Connection, w: &mut Connection) -> rusqlite::Result<(usize, Vec<Key>)> {
    let synced: Option<DateTime<Utc>> = w
        .query_row(
            "SELECT value FROM meta WHERE key = ?1",
            params![SYNCED],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .and_then(|s| at(&s));
    let mine: HashMap<Key, Val> = rows(w)?.into_iter().collect();
    let theirs: HashMap<Key, Val> = rows(src)?.into_iter().collect();
    let tx = w.transaction()?;
    let (mut n, mut stale) = (0, Vec::new());
    for (key, val) in &theirs {
        let newer = match mine.get(key) {
            Some(m) => match (at(&val.1), at(&m.1)) {
                (Some(t), Some(o)) => t > o,
                _ => false,
            },
            None => {
                let buried: Option<String> = tx
                    .query_row(
                        "SELECT value FROM meta WHERE key = ?1",
                        params![tomb(key)],
                        |r| r.get(0),
                    )
                    .optional()?;
                match buried.as_deref().map(|b| (at(b), at(&val.1))) {
                    // W1: надгробие новее строки — строку удалила эта сборка: удалить из ledger.sqlite.
                    Some((Some(b), Some(t))) if b > t => {
                        stale.push(key.clone());
                        continue;
                    }
                    // Строка новее надгробия (пересоздана старой сборкой после отката) или время не разобрано —
                    // строка живая: переносится, устаревшее надгробие снимается.
                    Some(_) => {
                        tx.execute("DELETE FROM meta WHERE key = ?1", params![tomb(key)])?;
                        true
                    }
                    None => true,
                }
            }
        };
        if !newer {
            continue;
        }
        let (tab, kind, id) = key;
        let (body, t) = val;
        n += if tab == "q" {
            tx.execute(
                "INSERT INTO wallet_queue (venue, body, updated_at, ver) VALUES (?1, ?2, ?3, 1)
                 ON CONFLICT(venue) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at,
                 ver = wallet_queue.ver + 1",
                params![id, body, t],
            )?
        } else {
            tx.execute(
                "INSERT INTO core_state (kind, id, body, updated_at, ver) VALUES (?1, ?2, ?3, ?4, 1)
                 ON CONFLICT(kind, id) DO UPDATE SET body = excluded.body, updated_at = excluded.updated_at,
                 ver = core_state.ver + 1",
                params![kind, id, body, t],
            )?
        };
    }
    // N2: строку удалила старая сборка — в ledger.sqlite её нет, хотя эта сборка её туда записала (отметка ok:<ключ>
    // с тем же временем изменения) и у себя она не менялась после отметки synced_at.
    if let Some(s) = synced {
        for (key, val) in &mine {
            if theirs.contains_key(key) || !at(&val.1).is_some_and(|t| t <= s) {
                continue;
            }
            let ok: Option<String> = tx
                .query_row(
                    "SELECT value FROM meta WHERE key = ?1",
                    params![okey(key)],
                    |r| r.get(0),
                )
                .optional()?;
            if ok.as_deref() == Some(val.1.as_str()) {
                del(&tx, key)?;
                tx.execute("DELETE FROM meta WHERE key = ?1", params![okey(key)])?;
                n += 1;
            }
        }
    }
    // W2: надгробия ключей stale снимаются только после выполненного удаления в ledger.sqlite (prune → mirror).
    tx.commit()?;
    Ok((n, stale))
}

/// Удаляет из ledger.sqlite строки, удалённые этой сборкой (sync_from: надгробия); надгробие снимается следующим
/// проходом зеркала только после выполненного удаления (W2). Принимает: писатель учёта, память зеркала, ключи.
/// Ошибок нет (не удалилось — надгробие остаётся, повтор при следующем запуске).
pub fn prune(ledger: &super::ledger_db::LedgerDb, seen: &Seen, stale: Vec<Key>) {
    for key in stale {
        let (s, k2) = (seen.clone(), key.clone());
        ledger.write_nowait_then(
            "зеркало состояния кошелька (удалённые)",
            move |l| del(l, &key),
            move |ok| {
                if ok {
                    s.lock().unwrap_or_else(|p| p.into_inner()).buried.push(k2);
                }
            },
        );
    }
}
