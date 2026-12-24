//! Файл: api/wallet_address.rs
//! Что делает: решение 622 (К23) — после пароля, ввода секрета и добавления кошелька сверяет адрес в записи каждого
//! кошелька DEX с адресом его ключа. Адрес ключа даёт адаптер (шлюз wallet_address), сам ключ сюда не приходит.
//! - записи нет — адрес записывается; тот же — ничего не делается, пулы не перечитываются;
//! - другой (файл секретов или база от другого кошелька, ключ заменили) — верен ключ: память исправляется сразу. Если
//!   прежний адрес отдавали чтению пулов, каждая площадка DEX снимает прочитанное сама по себе (шлюз
//!   wallet_address_moved); подписи нет только на той, которая ещё не сняла (wallet/read_address.rs settled). Мёртвый узел
//!   одной сети и зависшая база другие площадки не держат;
//! - ключа нет или он не читается — запись не меняется.
//!
//! Кто вызывает: api/wallets_migrate.rs (after_unlock ← api/secrets.rs unlock, put), api/wallets.rs (add).
//! От чего зависит: api/{state, wallets_chain, wallets_dex}.rs, settings/accounts/edit_address.rs, шлюз.
//! Настройки: нет.

use futures_util::future::{BoxFuture, join_all};

use crate::core::types::VenueId;
use crate::storage::journal::Level;

use super::state::AppState;

/// Кто меняет — для истории.
const BY: &str = "сверка с ключом (решение 622)";

/// Что делает: запускает сверку своей задачей (ответ интерфейсу её не ждёт). Ошибок нет.
pub fn spawn(st: &AppState) {
    let st = st.clone();
    tokio::spawn(async move { check(&st).await });
}

/// Что делает: сверяет все кошельки (см. шапку): сначала память всех, потом площадки и база — одновременно. Принимает:
/// состояние API. Ошибок нет: сбой записи — в журнал.
pub async fn check(st: &AppState) {
    let accounts = st.settings.accounts();
    let dex = super::wallets_chain::dex_ids(st).await;
    // Адрес у ключа один на все сети — отвечает первая площадка (из памяти, без узла).
    let Some(first) = dex.first() else {
        return;
    };
    let mut rest: Vec<BoxFuture<'_, ()>> = Vec::new();
    for w in accounts.wallets() {
        let Ok(venue) = super::wallets_dex::venue_as(st, &first.0, Some(&w.id)).await else {
            continue;
        };
        let Ok(key) = venue.wallet_address().await else {
            continue;
        };
        let Some(fixed) = accounts.address_fix(&w.id, &key, &dex) else {
            continue;
        };
        if fixed.reread {
            for id in &dex {
                rest.push(Box::pin(clear(st, id, w.id.clone())));
            }
        }
        rest.push(Box::pin(save(st, w.id, w.name, fixed.was)));
    }
    join_all(rest).await;
}

/// Площадка снимает прочитанное под чужим адресом, и подпись на ней открывается. Ошибок нет.
async fn clear(st: &AppState, id: &VenueId, wallet: String) {
    if let Ok(v) = st.registry.get(id).await {
        v.wallet_address_moved().await;
    }
    st.settings.accounts().address_cleared(&wallet, id);
}

/// Адрес из памяти — в базу. Ошибок нет: отказ базы — в журнал.
async fn save(st: &AppState, id: String, name: String, was: Option<String>) {
    if let Err(e) = st.settings.accounts().address_save(&id, was, BY).await {
        let text = format!("Кошелёк DEX «{name}»: адрес не записан в базу: {e}");
        let _ = st.journal.write(Level::Error, "wallets.changed", None, text, None).await;
    }
}
