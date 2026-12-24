//! Файл: api/wallet_address.rs
//! Что делает: решение 622 (К23) — после пароля, ввода секрета и добавления кошелька сверяет адрес в записи каждого
//! кошелька DEX с адресом его ключа. Адрес ключа даёт адаптер (шлюз wallet_address), сам ключ сюда не приходит.
//! - записи нет — адрес записывается; тот же — ничего не делается, пулы не перечитываются;
//! - другой (файл секретов или база от другого кошелька, ключ заменили) — верен ключ. Если адрес из записи уже отдавали
//!   чтению пулов, все площадки DEX сначала снимают прочитанное (шлюз wallet_address_moved), и только потом запись
//!   исправляется. До этого подписи этим кошельком нет (wallet/read_address.rs settled);
//! - ключа нет или он не читается — запись не меняется.
//!
//! Кто вызывает: api/secrets.rs (unlock, put), api/wallets.rs (add).
//! От чего зависит: api/{state, wallets_chain, wallets_dex}.rs, settings/accounts/edit_address.rs, шлюз.
//! Настройки: нет.

use crate::core::types::VenueId;
use crate::settings::accounts::edit_address::Match;
use crate::storage::journal::Level;

use super::state::AppState;

/// Кто меняет — для истории.
const BY: &str = "сверка с ключом (решение 622)";

/// Что делает: запускает сверку своей задачей (ответ интерфейсу её не ждёт). Ошибок нет.
pub fn spawn(st: &AppState) {
    let st = st.clone();
    tokio::spawn(async move { check(&st).await });
}

/// Что делает: сверяет все кошельки (см. шапку). Принимает: состояние API. Ошибок нет: сбой записи — в журнал.
pub async fn check(st: &AppState) {
    let accounts = st.settings.accounts();
    let _turn = accounts.address_turn().await;
    let dex = super::wallets_chain::dex_ids(st).await;
    // Адрес у ключа один на все сети — отвечает первая площадка.
    let Some(first) = dex.first() else {
        return;
    };
    for w in accounts.wallets() {
        let Ok(venue) = super::wallets_dex::venue_as(st, &first.0, Some(&w.id)).await else {
            continue;
        };
        let Ok(key) = venue.wallet_address().await else {
            continue;
        };
        let other = match accounts.address_seen(&w.id, &key) {
            Ok(Match::Same) | Err(_) => continue,
            Ok(m) => m == Match::Other,
        };
        if other {
            reread(st, &dex, &w.id).await;
        }
        if let Err(e) = accounts.set_address(&w.id, &key, BY).await {
            let text = format!("Кошелёк DEX «{}»: адрес не записан в базу: {e}", w.name);
            let _ = st.journal.write(Level::Error, "wallets.changed", None, text, None).await;
        }
        // Секреты закрыли посреди сверки, и чтение успело взять прежний адрес, — ещё раз.
        if other {
            reread(st, &dex, &w.id).await;
        }
    }
}

/// Что делает: адрес из записи отдавали чтению пулов — площадки DEX снимают прочитанное и читают заново. Принимает:
/// состояние API, площадки, кошелёк. Ошибок нет.
async fn reread(st: &AppState, dex: &[VenueId], wallet: &str) {
    if !st.settings.accounts().address_recall(wallet) {
        return;
    }
    for id in dex {
        if let Ok(v) = st.registry.get(id).await {
            v.wallet_address_moved().await;
        }
    }
}
