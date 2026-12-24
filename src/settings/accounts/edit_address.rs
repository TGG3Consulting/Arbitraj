//! Файл: settings/accounts/edit_address.rs
//! Что делает: решение 622 (К23, решение арбитра 29.11.2026) — публичный адрес кошелька DEX в его записи
//! (`dex_wallets.address`): им пулы, которым для eth_call нужен адрес кошелька, читаются до ввода пароля
//! (venues/bsc_dex/wallet/read_address.rs). Ключа здесь нет и он сюда не приходит: адрес даёт вызывающий.
//! - address_seen — сверка адреса ключа с записью: пусто, тот же, другой;
//! - set_address — запись: база и история «было/стало» → память → журнал. База не записалась — в памяти адрес всё равно
//!   новый (верен ключ), ошибка — вызывающему: расхождение найдётся снова после следующего запуска;
//! - address_given / address_recall — чей адрес из записи отдавали чтению: только эти пулы надо перечитать. address_recall
//!   сдвигает эпоху адреса — чтение пула, начатое раньше, свой итог не отдаёт (pools/load_epoch.rs).
//!
//! Деньги (подпись, очередь, адрес депозита) поле не читают — только ключ (wallet/signer.rs).
//! Кто вызывает: api/wallet_address.rs, venues/bsc_dex/wallet/read_address.rs, pools/load_epoch.rs.
//! От чего зависит: settings/accounts/{mod, edit, edit_map}.rs, storage/journal.
//! Настройки: нет.

use std::collections::BTreeSet;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use rusqlite::params;
use serde_json::json;

use crate::storage::journal::Level;

use super::edit::{EditError, Hist, JOURNAL_KIND};
use super::{Accounts, Wallet};

/// Память решения 622 (одна на процесс, как и кошельки).
#[derive(Default)]
pub struct Seen {
    /// Эпоха адреса: растёт, когда отданный чтению адрес оказался чужим.
    epoch: AtomicU64,
    /// Кошельки, чей адрес из записи отдавали чтению пулов при закрытых секретах.
    given: Mutex<BTreeSet<String>>,
    /// Сверка — строго по одной (api/wallet_address.rs).
    turn: tokio::sync::Mutex<()>,
}

/// Итог сверки адреса ключа с записью.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    /// В записи адреса нет (кошелёк новый или база до решения 622).
    Empty,
    Same,
    /// В записи адрес другого ключа.
    Other,
}

impl Accounts {
    /// Эпоха адреса (см. шапку). Ошибок нет.
    pub fn address_epoch(&self) -> u64 {
        self.address.epoch.load(Ordering::Acquire)
    }

    /// Очередь сверок: вторая ждёт первую (пароль и секрет ввели подряд). Ошибок нет.
    pub async fn address_turn(&self) -> tokio::sync::MutexGuard<'_, ()> {
        self.address.turn.lock().await
    }

    /// Отметка «адрес из записи отдан чтению пула». Принимает: id кошелька. Ошибок нет.
    pub fn address_given(&self, id: &str) {
        let mut given = self.address.given.lock().unwrap_or_else(|p| p.into_inner());
        if !given.contains(id) {
            given.insert(id.to_string());
        }
    }

    /// Что делает: снимает отметку address_given; она была — сдвигает эпоху (начатые чтения итог не отдадут) и пулы надо
    /// перечитать. Принимает: id кошелька. Возвращает: была ли отметка. Ошибок нет.
    pub fn address_recall(&self, id: &str) -> bool {
        let was = self.address.given.lock().unwrap_or_else(|p| p.into_inner()).remove(id);
        if was {
            self.address.epoch.fetch_add(1, Ordering::AcqRel);
        }
        was
    }

    /// Что делает: сверяет адрес ключа с записью. Принимает: id кошелька, адрес ключа (0x…). Возвращает: итог.
    /// Ошибки: Invalid (нет кошелька).
    pub fn address_seen(&self, id: &str, key: &str) -> Result<Match, EditError> {
        Ok(match self.must(id)?.address {
            None => Match::Empty,
            Some(a) if a.eq_ignore_ascii_case(key) => Match::Same,
            Some(_) => Match::Other,
        })
    }

    /// Что делает: записывает адрес кошелька (см. шапку). Принимает: id, адрес ключа (0x…), кто. Возвращает: запись
    /// кошелька. Ошибки: Invalid (нет кошелька), база (в памяти адрес уже новый).
    pub async fn set_address(&self, id: &str, key: &str, by: &str) -> Result<Wallet, EditError> {
        let _turn = self.writer.lock().await;
        let mut w = self.must(id)?;
        if w.address.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(key)) {
            return Ok(w);
        }
        let was = w.address.replace(key.to_string());
        let h = Hist {
            what: "wallet.address",
            target: id.to_string(),
            old: was.as_ref().map(|a| json!(a)),
            new: Some(json!(key)),
        };
        let (i, a) = (id.to_string(), key.to_string());
        let saved = self
            .commit(h, by, move |tx| {
                tx.execute("UPDATE dex_wallets SET address = ?2 WHERE id = ?1", params![i, a]).map(|_| ())
            })
            .await;
        self.put(w.clone());
        // Без Accounts::changed (как у версии исполнителя, решение 272 Б1): подписки кошельков не перезапускаются.
        let (level, text) = match was {
            None => (Level::Info, format!("Кошелёк DEX «{}»: адрес {key} записан ({by})", w.name)),
            Some(old) => (
                Level::Warn,
                format!("Кошелёк DEX «{}»: в записи был адрес {old}, у ключа — {key}; запись исправлена ({by})", w.name),
            ),
        };
        let _ = self.journal.write(level, JOURNAL_KIND, None, text, None).await;
        saved?;
        Ok(w)
    }
}
