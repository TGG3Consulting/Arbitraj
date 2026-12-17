//! Файл: settings/accounts/edit_list.rs
//! Что делает: решение 573 (требование Тиграна 17.12.2026) — направление «DEX ↔ DEX» сети ведут X кошельков: строка
//! «dex_dex» (новая база — «dex_dex@площадка DEX сети») → упорядоченный список кошельков (таблица dex_wallet_list,
//! порядок ord задаёт человек); для сделки цикла ядро берёт первый свободный (core/cycle_wallets.rs).
//! Совместимость: привязка строки в dex_wallet_map остаётся и при правке списка пишется = первый кошелёк — row_at
//! (читатели «есть ли кошелёк»: quoter_amount.rs, queue_gas.rs, api/wallets_net.rs) и старый бинарь (откат) видят
//! один кошелёк, как раньше. Список, чей первый кошелёк не совпадает с привязкой (привязку сменили прежним путём
//! map_set), не читается — действует привязка (список из одного). Миграция (один раз, при загрузке): привязка строки
//! DEX ↔ DEX без списка → список из одного кошелька (ord = 0), запись в журнал.
//! Правка — list_set: для каждого кошелька списка — проверки map_locked (существует, сеть строки — clash) и «кошелёк
//! одной сети в списке другой сети» — отказ; история «было/стало», журнал, сигнал изменений. Б3 (кошелёк с заёмщиком —
//! только строки DEX ↔ DEX) добавляет этап 6 вместе с записью заёмщика кошелька.
//! Кто вызывает: settings/accounts/db.rs (migrate_rows при загрузке), core/{cycle_wallets, cycle_risk, drawdown_fact,
//! cycle_watch}.rs (list_at), api/wallets_list.rs (list_at, list_set).
//! От чего зависит: settings/accounts/{mod, edit, edit_map, net_rows}.rs, storage/db.rs (dex_wallet_list), rusqlite.
//! Настройки: нет (список — экран «Маппинг кошельков»).

use std::collections::BTreeMap;

use chrono::Utc;
use rusqlite::{Connection, params};
use serde_json::json;

use super::edit::{EditError, Hist};
use super::net_rows::split;
use super::{Accounts, ROW_DEX_DEX};

/// Списки кошельков строк: ключ строки → кошельки по порядку.
type Lists = BTreeMap<String, Vec<String>>;

/// Что делает: строка — направление DEX ↔ DEX (со своей сетью или без). Принимает: ключ строки. Ошибок нет.
pub fn is_list_row(row: &str) -> bool {
    split(row).0 == ROW_DEX_DEX
}

/// Что делает: действующий список строки из состояния: список, если его первый = привязке; иначе привязка (один или
/// пусто). Удалённые кошельки отбрасываются. Принимает: состояние, ключ строки. Ошибок нет.
fn effective(st: &super::State, k: &str) -> Vec<String> {
    let first = st.map.get(k);
    match st.lists.get(k) {
        Some(l) if !l.is_empty() && l.first() == first => l
            .iter()
            .filter(|w| st.wallets.contains_key(w.as_str()))
            .cloned()
            .collect(),
        _ => first.cloned().into_iter().collect(),
    }
}

impl Accounts {
    /// Что делает: кошельки строки на площадке DEX `dex` по порядку (row_key: старая база — строка, новая — «строка@dex»).
    /// Читается из снимка без замка. Возвращает: пусто — строки нет. Ошибок нет.
    pub fn list_at(&self, row: &str, dex: &str) -> Vec<String> {
        self.list_of(&self.row_key(row, dex))
    }

    /// Что делает: кошельки строки по ключу строки (как в маппинге: «dex_dex» или «dex_dex@площадка»). Ошибок нет.
    pub fn list_of(&self, key: &str) -> Vec<String> {
        effective(&self.snap.load(), key)
    }

    /// Что делает: задаёт список кошельков строки DEX ↔ DEX (см. шапку). Принимает: ключ строки (как map_set), id
    /// кошельков по порядку (пусто — отвязать), кто. Возвращает: изменилось ли. Ошибки: Invalid (не строка DEX ↔ DEX,
    /// повтор кошелька, нет кошелька, сеть — clash, кошелёк в списке другой сети), база.
    pub async fn list_set(&self, row: &str, ids: Vec<String>, by: &str) -> Result<bool, EditError> {
        let _turn = self.writer.lock().await;
        if !is_list_row(row) {
            let why = format!(
                "Строка «{row}» — не DEX ↔ DEX: список кошельков только у неё (решение 573)"
            );
            return Err(EditError::Invalid(why));
        }
        for (i, id) in ids.iter().enumerate() {
            if ids[..i].contains(id) {
                return Err(EditError::Invalid(format!("Кошелёк {id} в списке дважды")));
            }
            self.must(id)?;
            self.clash(row, Some(id.as_str()))?;
            if let Some(other) = self.other_net_list(row, id) {
                let why =
                    format!("Кошелёк {id} уже в списке строки другой сети «{other}» (решение 540)");
                return Err(EditError::Invalid(why));
            }
        }
        let old = effective(&self.read(), row);
        if old == ids {
            return Ok(false);
        }
        let h = Hist {
            what: "map.list",
            target: row.to_string(),
            old: Some(json!(old)),
            new: Some(json!(ids)),
        };
        let (r, list, at) = (row.to_string(), ids.clone(), Utc::now().to_rfc3339());
        self.commit(h, by, move |tx| {
            tx.execute("DELETE FROM dex_wallet_list WHERE row = ?1", params![r])?;
            for (i, w) in list.iter().enumerate() {
                tx.execute(
                    "INSERT INTO dex_wallet_list (row, wallet, ord, updated_at) VALUES (?1, ?2, ?3, ?4)",
                    params![r, w, i as i64, at],
                )?;
            }
            match list.first() {
                Some(w) => tx.execute(
                    "INSERT INTO dex_wallet_map (row, wallet, updated_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(row) DO UPDATE SET wallet = excluded.wallet, updated_at = excluded.updated_at",
                    params![r, w, at],
                ),
                None => tx.execute("DELETE FROM dex_wallet_map WHERE row = ?1", params![r]),
            }
            .map(|_| ())
        })
        .await?;
        {
            let mut st = self.st.write().unwrap_or_else(|p| p.into_inner());
            match ids.first() {
                Some(w) => st.map.insert(row.to_string(), w.clone()),
                None => st.map.remove(row),
            };
            st.lists.insert(row.to_string(), ids.clone());
        }
        self.publish();
        let name = |id: &String| self.wallet(id).map_or_else(|| id.clone(), |w| w.name);
        let names = |l: &[String]| l.iter().map(name).collect::<Vec<_>>().join(", ");
        let text = format!(
            "Маппинг кошельков: {row} — список было [{}], стало [{}] ({by})",
            names(&old),
            names(&ids)
        );
        self.say(text).await;
        Ok(true)
    }

    /// Строка DEX ↔ DEX другой сети, в чьём списке уже есть кошелёк (новая база). Ошибок нет.
    fn other_net_list(&self, row: &str, id: &str) -> Option<String> {
        if !self.per_net() {
            return None;
        }
        let dex = split(row).1;
        let st = self.read();
        st.lists
            .iter()
            .filter(|(k, _)| is_list_row(k) && split(k).1 != dex)
            .find(|(k, _)| effective(&st, k).iter().any(|w| w == id))
            .map(|(k, _)| k.clone())
    }
}

/// Что делает: читает списки из базы и переносит привязки DEX ↔ DEX без списка в список из одного (миграция решения
/// 573, один раз). Принимает: соединение загрузки, привязки. Возвращает: списки и перенесённые строки (для журнала).
/// Ошибки: SQLite.
pub(crate) fn load_lists(
    c: &Connection,
    map: &BTreeMap<String, String>,
) -> rusqlite::Result<(Lists, Vec<String>)> {
    let mut lists: BTreeMap<String, Vec<String>> = BTreeMap::new();
    let mut q = c.prepare("SELECT row, wallet FROM dex_wallet_list ORDER BY row, ord")?;
    for r in q.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (row, w) = r?;
        lists.entry(row).or_default().push(w);
    }
    let mut moved = Vec::new();
    let at = Utc::now().to_rfc3339();
    for (row, w) in map.iter().filter(|(r, _)| is_list_row(r)) {
        if lists.contains_key(row) {
            continue;
        }
        c.execute(
            "INSERT INTO dex_wallet_list (row, wallet, ord, updated_at) VALUES (?1, ?2, 0, ?3)",
            params![row, w, at],
        )?;
        lists.insert(row.clone(), vec![w.clone()]);
        moved.push(format!("{row} → [{w}]"));
    }
    Ok((lists, moved))
}

#[cfg(test)]
#[path = "edit_list_tests.rs"]
mod tests;
