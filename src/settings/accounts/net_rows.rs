//! Файл: settings/accounts/net_rows.rs
//! Что делает: решение 540 (решение 517 п. 7 «у каждой сети свои кошельки DEX», изоляция сетей — решение 534) — строки
//! маппинга по сети. **Старая база** (живая база BSC, без метки storage/base_mark.rs): строка — как раньше (id биржи,
//! ROW_DEX_DEX, ROW_PROBE) — один кошелёк на все сети процесса, байт в байт. **Новая база:** строка всегда со своей
//! сетью — «<строка>@<id площадки DEX сети>» («bingx@base_dex», «dex_dex@bsc_dex», «probe@base_dex»): у каждой площадки
//! DEX сети свои кошельки; строка без сети в новой базе не читается. Кошелёк одной сети другой сетью не используется:
//! привязать кошелёк к строке сети X, если он уже привязан к строке другой сети, нельзя (clash). Нет строки сети —
//! направления этой сети, где нужен кошелёк, не торгуют с причиной NO_WALLET (core/dex_account.rs), чужой кошелёк
//! не берётся никогда.
//! Кто вызывает: core/dex_account.rs, core/{usdt_return, drawdown_fact, queue_gas, cycle_watch}.rs, адаптер DEX
//! (venues/bsc_dex/{ctx_wallet, venue}.rs, tokenlon/book.rs, check/quoter_amount.rs), settings/accounts/{chain_exec,
//! edit_map}.rs, api/wallets_net.rs.
//! От чего зависит: settings/accounts/mod.rs, storage/db.rs (метка новой базы — атомарное чтение).
//! Настройки: нет (маппинг — экран «Маппинг кошельков» и вкладка сети на экране «Площадки»).

use std::borrow::Cow;
use std::ops::Bound;

use super::edit::EditError;
use super::{Accounts, ROW_PROBE, Wallet};

/// Разделитель «строка@площадка DEX сети».
pub const SEP: char = '@';

/// Начало ключа строки «пробы» сети (ROW_PROBE + SEP; сверка — tests/net_wallets_540.rs) — поиск без склейки строки
/// на горячем пути.
pub const PROBE_AT: &str = "probe@";

/// Что делает: ключ строки сети. Принимает: строку (id биржи, ROW_DEX_DEX, ROW_PROBE), id площадки DEX сети.
/// Ошибок нет.
pub fn key(row: &str, dex: &str) -> String {
    format!("{row}{SEP}{dex}")
}

/// Что делает: строка и площадка DEX сети из ключа («bingx@base_dex» → («bingx», Some(«base_dex»)); без «@» — сети
/// нет). Ошибок нет.
pub fn split(k: &str) -> (&str, Option<&str>) {
    match k.split_once(SEP) {
        Some((row, dex)) => (row, Some(dex)),
        None => (k, None),
    }
}

impl Accounts {
    /// Что делает: строки маппинга по сети — новая база (метка storage/base_mark.rs). Ошибок нет.
    pub fn per_net(&self) -> bool {
        self.db.new_base()
    }

    /// Что делает: ключ строки направления площадки DEX `dex`: старая база — сама строка (как раньше), новая —
    /// «строка@dex». Принимает: строку, id площадки DEX. Ошибок нет.
    pub fn row_key<'a>(&self, row: &'a str, dex: &str) -> Cow<'a, str> {
        if self.per_net() {
            Cow::Owned(key(row, dex))
        } else {
            Cow::Borrowed(row)
        }
    }

    /// Что делает: id кошелька строки на площадке DEX `dex` (row по row_key). None — строки нет. Ошибок нет.
    pub fn row_at(&self, row: &str, dex: &str) -> Option<String> {
        self.row(&self.row_key(row, dex))
    }

    /// Что делает: строки площадки DEX `dex` без сети (строка, id кошелька): старая база — все строки (как rows()),
    /// новая — только строки «…@dex». Ошибок нет.
    pub fn rows_at(&self, dex: &str) -> Vec<(String, String)> {
        let all = self.rows();
        if !self.per_net() {
            return all;
        }
        all.into_iter()
            .filter_map(|(k, w)| match split(&k) {
                (row, Some(d)) if d == dex => Some((row.to_string(), w)),
                _ => None,
            })
            .collect()
    }

    /// Что делает: строки кошелька на площадке DEX `dex` без сети: старая база — rows_of (как раньше); `dex` пусто —
    /// строки всех сетей без сети (экран «Кошельки DEX», core/queue_gas.rs buy_venues). Ошибок нет.
    pub fn rows_of_at(&self, id: &str, dex: &str) -> Vec<String> {
        if dex.is_empty() {
            let rows = self.rows_of(id).into_iter();
            return rows.map(|k| split(&k).0.to_string()).collect();
        }
        self.rows_at(dex)
            .into_iter()
            .filter(|(_, w)| w == id)
            .map(|(r, _)| r)
            .collect()
    }

    /// Что делает: with_wallet глазами площадки `venue` без копии записи (решение 401): без счёта в новой базе — кошелёк
    /// строки «пробы» ЭТОЙ сети («probe@venue»: поиск по снимку без строки и копии — горячий путь котировки, сторож
    /// tests/pool_pass_hot_guard.rs); со счётом и в старой базе — with_wallet как раньше. Ошибок нет.
    pub fn with_wallet_on<R>(
        &self,
        venue: &str,
        account: Option<&str>,
        f: impl FnOnce(Option<&Wallet>) -> R,
    ) -> R {
        if account.is_some() || !self.per_net() {
            return self.with_wallet(account, f);
        }
        let s = self.snap.load();
        let id = s
            .map
            .range::<str, _>((Bound::Included(PROBE_AT), Bound::Unbounded))
            .take_while(|(k, _)| k.starts_with(PROBE_AT))
            .find(|(k, _)| &k[PROBE_AT.len()..] == venue)
            .map(|(_, w)| w);
        f(id.and_then(|i| s.wallets.get(i)))
    }

    /// Что делает: проверка привязки в новой базе (edit_map.rs map_locked). Старая база и отвязка — без проверки (как
    /// раньше). Принимает: ключ строки, id кошелька (None — отвязать). Ошибки: Invalid — строка без сети; кошелёк уже
    /// привязан к строке другой сети.
    pub(crate) fn clash(&self, row: &str, wallet: Option<&str>) -> Result<(), EditError> {
        match self.clash_why(row, wallet) {
            Some(why) => Err(EditError::Invalid(why)),
            None => Ok(()),
        }
    }

    /// Причина отказа clash (None — можно). Ошибок нет.
    fn clash_why(&self, row: &str, wallet: Option<&str>) -> Option<String> {
        let id = wallet?;
        if !self.per_net() {
            return None;
        }
        let Some(dex) = split(row).1 else {
            return Some(format!(
                "Строка маппинга «{row}» без сети: в новой базе строка — «строка{SEP}площадка DEX сети» (решение 540)"
            ));
        };
        let other = self
            .rows_of(id)
            .into_iter()
            .find(|k| split(k).1.is_some_and(|d| d != dex))?;
        let name = self.wallet(id).map(|w| w.name).unwrap_or_else(|| id.into());
        Some(format!(
            "Кошелёк «{name}» уже привязан к строке другой сети «{other}»: кошелёк одной сети другой сетью не \
             используется (решение 540)"
        ))
    }
}
