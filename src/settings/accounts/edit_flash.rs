//! Файл: settings/accounts/edit_flash.rs
//! Что делает: решение 566 (проект DEX↔DEX 4.5, Б3, К9, Н24) — запись кошелька: контракт-заёмщик FlashCycle по
//! площадке DEX сети (адрес заёмщика, его исполнитель и версия исполнителя после «Проверить подключение»), таблица
//! dex_wallet_flash (кошелёк, площадка) — одинаково у домашней и у других сетей кошелька. Отдельная таблица, а не столбцы
//! dex_wallets / dex_wallet_exec: строка исполнителя другой сети удаляется целиком при снятии исполнителя
//! (chain_exec.rs set_executor_at) — заёмщик в ней пропал бы молча; старый бинарь (откат) новую таблицу не читает.
//! Б3 (обе стороны): заёмщик записывается, только если кошелёк не привязан ни к одной строке, кроме DEX ↔ DEX (в том числе
//! к строке «пробы»); привязку кошелька с заёмщиком к строке не DEX ↔ DEX запрещает edit_map.rs (map_locked).
//! Признак «заёмщик допущен» (flash_admitted): заёмщик записан, сверен (исполнитель и версия записаны сверкой) и кошелёк
//! не привязан к строкам не DEX ↔ DEX (снимок `foreign` — пересчитывается при каждой публикации снимка, publish) — горячий
//! путь (Ctx::exec_info) читает снимок без замка и без копий.
//! Адрес заёмщика пишется без версии (не сверен — не допущен); исполнитель и версию пишет только сверка
//! (venues/bsc_dex/exec/flash/onchain.rs), если адрес заёмщика тот же.
//! Кто вызывает: settings/accounts/{db, mod, edit_map}.rs, venues/bsc_dex (ctx_flash.rs, exec/flash/*), core
//! (cycle_wallets.rs borrower_ok), api/borrower.rs.
//! От чего зависит: settings/accounts/{mod, edit, edit_map, net_rows}.rs, storage/db.rs (dex_wallet_flash).
//! Настройки: нет (экран «Маппинг кошельков» → «Заёмщик FlashCycle»).

use std::collections::{BTreeMap, BTreeSet};

use chrono::Utc;
use rusqlite::{Connection, params};
use serde::Serialize;
use serde_json::json;

use crate::storage::journal::Level;

use super::edit::{EditError, Hist, JOURNAL_KIND};
use super::net_rows::split;
use super::{Accounts, ROW_DEX_DEX, State, Wallet};

/// Заёмщик FlashCycle кошелька на площадке DEX (строка dex_wallet_flash).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct FlashAt {
    /// Адрес заёмщика (0x…, нижний регистр).
    pub borrower: String,
    /// Исполнитель заёмщика (= заёмщик.create(1)); пишет сверка. None — не сверен.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub executor: Option<String>,
    /// Версия исполнителя заёмщика по коду в сети («v5» / «v6»); пишет сверка. None — не сверен.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
}

/// Что делает: читает заёмщиков из базы в записи кошельков (db.rs load). Ошибки: SQLite.
pub(crate) fn load(c: &Connection, wallets: &mut BTreeMap<String, Wallet>) -> rusqlite::Result<()> {
    let mut q = c.prepare("SELECT wallet, venue, borrower, executor, version FROM dex_wallet_flash")?;
    let rows = q.query_map([], |r| {
        let f = FlashAt {
            borrower: r.get(2)?,
            executor: r.get(3)?,
            version: r.get(4)?,
        };
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, f))
    })?;
    for row in rows {
        let (id, venue, f) = row?;
        if let Some(w) = wallets.get_mut(&id) {
            w.flash.insert(venue, f);
        }
    }
    Ok(())
}

/// Что делает: состояние со снимком «кошельки, привязанные к строкам не DEX ↔ DEX» (Б3). Ошибок нет.
pub(crate) fn sealed(mut st: State) -> State {
    st.foreign = st
        .map
        .iter()
        .filter(|(k, _)| split(k).0 != ROW_DEX_DEX)
        .map(|(_, w)| w.clone())
        .collect::<BTreeSet<String>>();
    st
}

/// Что делает: строка маппинга — DEX ↔ DEX (старая база — «dex_dex», новая — «dex_dex@площадка»). Ошибок нет.
pub fn is_dex_dex(row: &str) -> bool {
    split(row).0 == ROW_DEX_DEX
}

impl Accounts {
    /// Что делает: допущенный заёмщик кошелька счёта на площадке `venue` (см. шапку) — из снимка без замка. Принимает:
    /// площадку, id счёта (None — «пробы»: заёмщика нет никогда), что сделать. Возвращает: итог `f`. Ошибок нет.
    pub fn flash_admitted<R>(&self, venue: &str, account: Option<&str>, f: impl FnOnce(Option<&FlashAt>) -> R) -> R {
        let s = self.snap.load();
        let found = account
            .filter(|id| !s.foreign.contains(*id))
            .and_then(|id| s.wallets.get(id))
            .and_then(|w| w.flash.get(venue))
            .filter(|x| x.executor.is_some() && x.version.is_some());
        f(found)
    }

    /// Что делает: Б3 — причина, по которой кошельку нельзя записать заёмщика (привязан к строке не DEX ↔ DEX). None —
    /// можно. Ошибок нет.
    pub fn flash_refusal(&self, id: &str) -> Option<String> {
        let rows: Vec<String> = self.rows_of(id).into_iter().filter(|r| !is_dex_dex(r)).collect();
        if rows.is_empty() {
            return None;
        }
        Some(format!(
            "кошелёк привязан к строкам {} — заёмщик FlashCycle только у кошелька направления DEX ↔ DEX (Б3: исполнитель \
             заёмщика не должен попасть сделкам бирж); отвяжите кошелёк или возьмите другой",
            rows.join(", ")
        ))
    }

    /// Что делает: у кошелька записан заёмщик хотя бы в одной сети (Б3 для map_locked). Ошибок нет.
    pub fn has_flash(&self, id: &str) -> bool {
        self.read().wallets.get(id).is_some_and(|w| !w.flash.is_empty())
    }

    /// Что делает: записать (Some) или снять (None) адрес заёмщика кошелька на площадке `venue`; исполнитель и версия
    /// сбрасываются (не сверен — не допущен). Принимает: площадку, id, адрес (0x…), кто. Возвращает: запись кошелька.
    /// Ошибки: Invalid — нет кошелька, Б3 (привязан к строке не DEX ↔ DEX); база.
    pub async fn set_borrower(&self, venue: &str, id: &str, borrower: Option<String>, by: &str) -> Result<Wallet, EditError> {
        let _turn = self.writer.lock().await;
        let mut w = self.must(id)?;
        let borrower = borrower.map(|b| b.trim().to_ascii_lowercase());
        if borrower.is_some()
            && let Some(why) = self.flash_refusal(id)
        {
            return Err(EditError::Invalid(why));
        }
        let old = w.flash.get(venue).map(|f| f.borrower.clone());
        if old == borrower {
            return Ok(w);
        }
        let h = Hist {
            what: "wallet.borrower",
            target: format!("{id}@{venue}"),
            old: old.as_ref().map(|x| json!(x)),
            new: borrower.as_ref().map(|x| json!(x)),
        };
        let (i, v, b) = (id.to_string(), venue.to_string(), borrower.clone());
        self.commit(h, by, move |tx| {
            match b {
                Some(b) => tx.execute(
                    "INSERT INTO dex_wallet_flash (wallet, venue, borrower, executor, version, updated_at) \
                     VALUES (?1, ?2, ?3, NULL, NULL, ?4) ON CONFLICT(wallet, venue) DO UPDATE SET borrower = ?3, \
                     executor = NULL, version = NULL, updated_at = ?4",
                    params![i, v, b, Utc::now().to_rfc3339()],
                ),
                None => tx.execute("DELETE FROM dex_wallet_flash WHERE wallet = ?1 AND venue = ?2", params![i, v]),
            }
            .map(|_| ())
        })
        .await?;
        let shown = borrower.clone().unwrap_or_else(|| "снят".into());
        match borrower {
            Some(b) => w.flash.insert(venue.to_string(), FlashAt { borrower: b, ..FlashAt::default() }),
            None => w.flash.remove(venue),
        };
        self.put(w.clone());
        self.say(format!("Кошелёк DEX «{}» на {venue}: заёмщик FlashCycle {shown} ({by})", w.name)).await;
        Ok(w)
    }

    /// Что делает: исполнитель и версия заёмщика после сверки кода в сети — только если адрес заёмщика тот же (иначе
    /// ничего: сменили между сверкой и записью). Общий сигнал «кошельки изменились» не поднимается (как edit_version.rs,
    /// ревью 272 Б1). Принимает: площадку, id, сверенный адрес заёмщика, исполнитель, версию (None — сверка не прошла),
    /// кто. Возвращает: запись кошелька. Ошибки: Invalid (нет кошелька), база.
    pub async fn set_borrower_checked(
        &self,
        venue: &str,
        id: &str,
        borrower: &str,
        checked: (Option<String>, Option<String>),
        by: &str,
    ) -> Result<Wallet, EditError> {
        let _turn = self.writer.lock().await;
        let mut w = self.must(id)?;
        let Some(cur) = w.flash.get(venue).cloned() else { return Ok(w) };
        if !cur.borrower.eq_ignore_ascii_case(borrower) || (cur.executor.clone(), cur.version.clone()) == checked {
            return Ok(w);
        }
        let h = Hist {
            what: "wallet.borrower_version",
            target: format!("{id}@{venue}"),
            old: Some(json!({"executor": cur.executor, "version": cur.version})),
            new: Some(json!({"executor": checked.0, "version": checked.1})),
        };
        let (i, v, (x, ver)) = (id.to_string(), venue.to_string(), checked.clone());
        self.commit(h, by, move |tx| {
            tx.execute(
                "UPDATE dex_wallet_flash SET executor = ?3, version = ?4, updated_at = ?5 WHERE wallet = ?1 AND venue = ?2",
                params![i, v, x, ver, Utc::now().to_rfc3339()],
            )
            .map(|_| ())
        })
        .await?;
        let text = format!(
            "Кошелёк DEX «{}» на {venue}: заёмщик {} — {} ({by})",
            w.name,
            cur.borrower,
            match &checked.1 {
                Some(v) => format!("сверен, исполнитель {} версии {v}", checked.0.as_deref().unwrap_or("?")),
                None => "не сверен".into(),
            }
        );
        w.flash.insert(venue.to_string(), FlashAt { borrower: cur.borrower, executor: checked.0, version: checked.1 });
        self.put(w.clone());
        let _ = self.journal.write(Level::Info, JOURNAL_KIND, None, text, None).await;
        Ok(w)
    }
}
