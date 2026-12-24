//! Файл: settings/accounts/edit_address.rs
//! Что делает: решение 622 (К23, решение арбитра 29.11.2026) — публичный адрес кошелька DEX в его записи
//! (`dex_wallets.address`): им пулы, которым для eth_call нужен адрес кошелька, читаются до ввода пароля
//! (venues/bsc_dex/wallet/read_address.rs). Ключа здесь нет и он сюда не приходит: адрес даёт вызывающий.
//! - address_fix — сверка адреса ключа с записью и исправление ПАМЯТИ: без ожиданий, базу и узлы не ждёт;
//! - address_save — затем запись в базу с историей «было/стало» и журналом; зависла или отказала — память верна;
//! - put — запись кошелька в память прочими правками адрес не меняет (вынесено из edit_map.rs);
//! - address_given — «адрес из записи отдан чтению пула»; адрес оказался чужим — каждая площадка DEX снимает своё
//!   прочитанное и отмечает это address_cleared; до того address_open запрещает подпись только на ней.
//!
//! Деньги (подпись, очередь, адрес депозита) поле не читают — только ключ (wallet/signer.rs).
//! Кто вызывает: api/wallet_address.rs, venues/bsc_dex/wallet/read_address.rs, pools/load_epoch.rs.
//! От чего зависит: settings/accounts/{mod, edit, edit_map}.rs, storage/journal.
//! Настройки: нет.

use std::collections::{BTreeSet, HashMap};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use rusqlite::params;
use serde_json::json;

use crate::core::types::VenueId;
use crate::storage::journal::Level;

use super::edit::{EditError, Hist, JOURNAL_KIND};
use super::{Accounts, State, Wallet};

/// Память решения 622 (одна на процесс, как и кошельки).
#[derive(Default)]
pub struct Seen {
    /// Эпоха адреса: растёт, когда отданный чтению адрес оказался чужим.
    epoch: AtomicU64,
    /// Кошельки, чей адрес из записи отдавали чтению пулов при закрытых секретах.
    given: Mutex<BTreeSet<String>>,
    /// (кошелёк, площадка) → сколько раз прочитанное надо снять; `waits` — сумма: 0 — подпись замка не берёт.
    stale: Mutex<HashMap<(String, String), usize>>,
    waits: AtomicUsize,
}

/// Исправленная в памяти запись (Accounts::address_fix).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fixed {
    /// Адрес, который был в записи; None — не было.
    pub was: Option<String>,
    /// Под прежним адресом читали пулы: каждая площадка снимает прочитанное и зовёт address_cleared.
    pub reread: bool,
}

impl Accounts {
    /// Эпоха адреса (см. шапку). Ошибок нет.
    pub fn address_epoch(&self) -> u64 {
        self.address.epoch.load(Ordering::Acquire)
    }

    /// Отметка «адрес из записи отдаётся чтению пула» — ставится ДО чтения записи. Принимает: id кошелька. Ошибок нет.
    pub fn address_given(&self, id: &str) {
        let mut given = self.address.given.lock().unwrap_or_else(|p| p.into_inner());
        if !given.contains(id) {
            given.insert(id.to_string());
        }
    }

    /// Можно ли подписывать кошельком на площадке: прочитанное под чужим адресом на ней снято. Обычно — одно атомарное
    /// чтение, без замка. Принимает: id кошелька, площадку. Ошибок нет.
    pub fn address_open(&self, id: &str, venue: &str) -> bool {
        if self.address.waits.load(Ordering::Acquire) == 0 {
            return true;
        }
        let stale = self.address.stale.lock().unwrap_or_else(|p| p.into_inner());
        !stale.contains_key(&(id.to_string(), venue.to_string()))
    }

    /// Что делает: сверяет адрес ключа с записью; другой или пусто — исправляет память (см. шапку). Порядок: запрет
    /// подписи на площадках → память → отметка чтения, поэтому подпись не проскочит. Принимает: id кошелька, адрес ключа
    /// (0x…), площадки DEX. Возвращает: что исправлено; None — адрес тот же или кошелька нет. Ошибок нет.
    pub fn address_fix(&self, id: &str, key: &str, dex: &[VenueId]) -> Option<Fixed> {
        let same = |w: &Wallet| w.address.as_deref().is_some_and(|a| a.eq_ignore_ascii_case(key));
        if same(&self.wallet(id)?) {
            return None;
        }
        self.stale(id, dex, true);
        let was = self.edit(|st| {
            let w = st.wallets.get_mut(id)?;
            (!same(w)).then(|| w.address.replace(key.to_string()))
        });
        let given = |id: &str| self.address.given.lock().unwrap_or_else(|p| p.into_inner()).remove(id);
        let reread = matches!(was, Some(Some(_))) && given(id);
        if reread {
            self.address.epoch.fetch_add(1, Ordering::AcqRel);
        } else {
            self.stale(id, dex, false);
        }
        was.map(|was| Fixed { was, reread })
    }

    /// Площадка сняла прочитанное под чужим адресом — подпись на ней открыта. Ошибок нет.
    pub fn address_cleared(&self, id: &str, venue: &VenueId) {
        self.stale(id, std::slice::from_ref(venue), false);
    }

    /// Счёт «надо снять»: `on` — плюс один каждой площадке, иначе минус один. Ошибок нет.
    fn stale(&self, id: &str, dex: &[VenueId], on: bool) {
        let mut m = self.address.stale.lock().unwrap_or_else(|p| p.into_inner());
        for v in dex {
            let key = (id.to_string(), v.0.clone());
            if on {
                *m.entry(key).or_default() += 1;
            } else if let Some(n) = m.get_mut(&key) {
                *n -= 1;
                if *n == 0 {
                    m.remove(&key);
                }
            }
        }
        self.address.waits.store(m.values().sum(), Ordering::Release);
    }

    /// Правка состояния в памяти под замком записи и новый снимок. Ошибок нет.
    fn edit<R>(&self, f: impl FnOnce(&mut State) -> R) -> R {
        let out = f(&mut self.st.write().unwrap_or_else(|p| p.into_inner()));
        self.publish();
        out
    }

    /// Обновляет кошелёк в памяти. Адрес — всегда тот, что в памяти: его меняет только address_fix (решение 622), а копия
    /// вызывающего снята до ожидания базы. Ошибок нет.
    pub(crate) fn put(&self, mut w: Wallet) {
        let mut st = self.st.write().unwrap_or_else(|p| p.into_inner());
        if let Some(now) = st.wallets.get(&w.id) {
            w.address = now.address.clone();
        }
        st.wallets.insert(w.id.clone(), w);
        drop(st);
        self.publish();
    }

    /// Что делает: пишет адрес из памяти в базу (см. шапку). Принимает: id кошелька, прежний адрес, кто. Ошибки: Invalid
    /// (кошелька или адреса нет), база.
    pub async fn address_save(&self, id: &str, was: Option<String>, by: &str) -> Result<(), EditError> {
        let _turn = self.writer.lock().await;
        let w = self.must(id)?;
        let key = w.address.ok_or_else(|| EditError::Invalid(format!("Кошелёк {id}: адреса в записи нет")))?;
        let (level, text) = match &was {
            None => (Level::Info, format!("Кошелёк DEX «{}»: адрес {key} записан ({by})", w.name)),
            Some(old) => (
                Level::Warn,
                format!("Кошелёк DEX «{}»: в записи был адрес {old}, у ключа — {key}; запись исправлена ({by})", w.name),
            ),
        };
        let h = Hist {
            what: "wallet.address",
            target: id.to_string(),
            old: was.map(|a| json!(a)),
            new: Some(json!(key)),
        };
        let i = id.to_string();
        self.commit(h, by, move |tx| {
            tx.execute("UPDATE dex_wallets SET address = ?2 WHERE id = ?1", params![i, key]).map(|_| ())
        })
        .await?;
        // Без Accounts::changed (как у версии исполнителя, решение 272 Б1): подписки кошельков не перезапускаются.
        let _ = self.journal.write(level, JOURNAL_KIND, None, text, None).await;
        Ok(())
    }
}
