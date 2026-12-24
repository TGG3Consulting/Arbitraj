//! Файл: settings/accounts/db.rs
//! Что делает: загрузка кошельков DEX, маппинга и служебных отметок из SQLite (таблицы dex_wallets, dex_wallet_map,
//! dex_wallet_meta, решение 432 — dex_wallet_exec; решение 573 — dex_wallet_list, edit_list.rs; storage/db.rs) и чтение
//! истории изменений (dex_wallet_history).
//! Кто вызывает: settings/store.rs (Store::load), api/wallets.rs (история).
//! От чего зависит: settings/accounts/mod.rs, storage/db.rs, storage/journal.rs.
//! Настройки: нет.

use std::collections::BTreeMap;
use std::sync::{Arc, RwLock};

use rusqlite::params;
use serde_json::{Value, json};

use crate::storage::db::{Db, DbError};
use crate::storage::journal::Journal;

use super::{Accounts, State, Wallet};

/// Отметка «перенос выполнен или не нужен».
pub(crate) const META_MIGRATED: &str = "migrated";
/// id кошелька переноса.
pub(crate) const META_LEGACY: &str = "legacy";
/// Следующий номер id кошелька.
pub(crate) const META_NEXT: &str = "next_id";

impl Accounts {
    /// Загружает всё из базы. Принимает: базу и журнал (в него пишутся изменения). Ошибки: база.
    pub async fn load(db: Db, journal: Journal) -> Result<Self, DbError> {
        let (st, moved) = db
            .call(|c| {
                let mut wallets = BTreeMap::new();
                let mut q = c.prepare(
                    "SELECT id, name, secret, executor, queue_key, created_at, executor_version, executor_wrapped, address \
                     FROM dex_wallets",
                )?;
                let rows = q.query_map([], |r| {
                    Ok(Wallet {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        secret: r.get(2)?,
                        executor: r.get(3)?,
                        queue_key: r.get(4)?,
                        created_at: r.get(5)?,
                        executor_version: r.get(6)?,
                        executor_wrapped: r.get(7)?,
                        address: r.get(8)?,
                        chains: BTreeMap::new(),
                        flash: BTreeMap::new(),
                    })
                })?;
                for w in rows {
                    let w = w?;
                    wallets.insert(w.id.clone(), w);
                }
                // Решение 432: исполнители на площадках DEX других сетей (строки без кошелька не читаются).
                let mut q = c.prepare(
                    "SELECT wallet, venue, executor, executor_version, executor_wrapped FROM dex_wallet_exec",
                )?;
                let rows = q.query_map([], |r| {
                    let x = super::chain_exec::ExecAt {
                        executor: r.get(2)?,
                        executor_version: r.get(3)?,
                        executor_wrapped: r.get(4)?,
                    };
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, x))
                })?;
                for row in rows {
                    let (id, venue, x) = row?;
                    if let Some(w) = wallets.get_mut(&id) {
                        w.chains.insert(venue, x);
                    }
                }
                // Решение 566: заёмщики FlashCycle кошельков (edit_flash.rs).
                super::edit_flash::load(c, &mut wallets)?;
                let mut map = BTreeMap::new();
                let mut q = c.prepare("SELECT row, wallet FROM dex_wallet_map")?;
                for r in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
                    let (row, w) = r?;
                    map.insert(row, w);
                }
                // Решение 573: списки кошельков строк DEX ↔ DEX; привязка без списка — список из одного (один раз).
                let (lists, moved) = super::edit_list::load_lists(c, &map)?;
                let mut meta = BTreeMap::new();
                let mut q = c.prepare("SELECT key, value FROM dex_wallet_meta")?;
                for r in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get(1)?)))? {
                    let (k, v): (String, String) = r?;
                    meta.insert(k, v);
                }
                let st = State {
                    wallets,
                    map,
                    lists,
                    legacy: meta.get(META_LEGACY).cloned(),
                    migrated: meta.contains_key(META_MIGRATED),
                    next: meta
                        .get(META_NEXT)
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(1),
                    foreign: Default::default(),
                };
                Ok((st, moved))
            })
            .await?;
        if !moved.is_empty() {
            let text = format!("Маппинг кошельков: привязка DEX ↔ DEX → список из одного кошелька (решение 573): {}", moved.join("; "));
            let _ = journal.write(crate::storage::journal::Level::Info, super::edit::JOURNAL_KIND, None, text, None).await;
        }
        let snap = Arc::new(arc_swap::ArcSwap::from_pointee(super::edit_flash::sealed(st.clone())));
        Ok(Self {
            db,
            journal,
            snap,
            st: Arc::new(RwLock::new(st)),
            writer: Arc::new(tokio::sync::Mutex::new(())),
            changed: Arc::new(tokio::sync::watch::Sender::new(0)),
            legacy: Arc::default(),
            address: Arc::default(),
        })
    }

    /// История изменений кошельков и маппинга, новые первыми. Принимает: сколько записей (задаёт интерфейс).
    /// Ошибки: база.
    pub async fn history(&self, limit: u32) -> Result<Vec<Value>, DbError> {
        self.db
            .call(move |c| {
                let mut st = c.prepare(
                    "SELECT what, target, old_value, new_value, changed_by, changed_at FROM dex_wallet_history
                     ORDER BY id DESC LIMIT ?1",
                )?;
                let it = st.query_map(params![limit], |r| {
                    Ok(json!({
                        "what": r.get::<_, String>(0)?,
                        "target": r.get::<_, String>(1)?,
                        "old": parse(r.get(2)?),
                        "new": parse(r.get(3)?),
                        "by": r.get::<_, String>(4)?,
                        "at": r.get::<_, String>(5)?,
                    }))
                })?;
                it.collect()
            })
            .await
    }
}

/// Значение из истории (JSON-текст) → JSON; повреждённый — строкой как есть. Ошибок нет.
fn parse(text: Option<String>) -> Value {
    match text {
        Some(t) => serde_json::from_str(&t).unwrap_or(Value::String(t)),
        None => Value::Null,
    }
}
