//! Файл: api/wallets_net.rs
//! Что делает: решение 540 (517 п. 7) — строки маппинга кошельков по сети для новой базы: на каждую площадку DEX
//! процесса (сеть) — строки её бирж «<биржа>@<площадка DEX>» (биржа с venue.account_chain другой сети — нет строки:
//! в этой сети она не работает, решение 534), «dex_dex@<площадка DEX>» и «probe@<площадка DEX>». Старая база сюда не
//! приходит (api/wallets_view.rs rows — прежний список, кошелёк на все сети).
//! Кто вызывает: api/wallets_view.rs (rows).
//! От чего зависит: api/{state, wallets_chain}.rs, core/{chain, cex_account}.rs, settings/accounts/net_rows.rs.
//! Настройки: dex.chain площадки DEX, venue.account_chain биржи (только чтение).

use crate::core::types::{ChainId, VenueId};
use crate::settings::accounts::net_rows::key;
use crate::settings::accounts::{ROW_DEX_DEX, ROW_PROBE};

use super::state::AppState;

/// Что делает: строки новой базы (ключ, вид — «cex» / «dex_dex» / «probe») по площадкам DEX реестра шлюза.
/// Принимает: состояние API, биржи реестра (по порядку). Ошибок нет.
pub async fn rows(st: &AppState, cex: &[String]) -> Vec<(String, &'static str)> {
    let mut out = Vec::new();
    for dex in super::wallets_chain::dex_ids(st).await {
        let chain = crate::core::chain::chain_at(&st.settings, &dex).ok();
        for c in cex {
            let own = |ch: &ChainId| {
                crate::core::cex_account::keeps(&st.settings, &VenueId(c.clone()), ch)
            };
            if chain.as_ref().is_none_or(own) {
                out.push((key(c, &dex.0), "cex"));
            }
        }
        out.push((key(ROW_DEX_DEX, &dex.0), "dex_dex"));
        out.push((key(ROW_PROBE, &dex.0), "probe"));
    }
    out
}
