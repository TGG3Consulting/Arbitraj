//! Файл: api/wallets_sources.rs
//! Что делает: какие внешние источники цены настроены у площадки DEX — признаки для блоков ручной котировки на экране
//! «Маппинг кошельков» (вынесено из api/wallets_view.rs без смены поведения, Н9).
//! Кто вызывает: api/wallets_view.rs. От чего зависит: api/state.rs, settings, venues/bsc_dex/tokenlon.
//! Настройки (только читает): адреса источников (*.base_url, renegade.auth_url), tokenlon.publisher_url, clipper.pools.

use super::state::AppState;

/// Задан ли адрес источника у площадки. Принимает: площадку, имя настройки. Ошибок нет (не задан — нет).
pub(super) fn url_set(st: &AppState, venue: &str, key: &str) -> bool {
    let at = crate::settings::read::At {
        venue: Some(venue),
        coin: None,
    };
    st.settings.text(key, at).is_ok_and(|s| !s.is_empty())
}

/// Пары монет Tokenlon площадки для экрана. None — источник не настроен.
pub(super) fn tokenlon_pairs(st: &AppState, venue: &str) -> Option<serde_json::Value> {
    if !tokenlon_configured(st, venue) {
        return None;
    }
    let chain = crate::settings::evm_profiles::ETHEREUM_MAINNET;
    serde_json::to_value(crate::venues::bsc_dex::tokenlon::wallet_pairs(
        &st.settings,
        venue,
        chain,
    )?)
    .ok()
}

/// Настроен ли издатель Tokenlon у площадки. Ошибок нет.
pub(super) fn tokenlon_configured(st: &AppState, venue: &str) -> bool {
    let at = crate::settings::read::At {
        venue: Some(venue),
        coin: None,
    };
    crate::venues::bsc_dex::tokenlon::publisher_network(
        st.settings.integer("dex.evm_chain_id", at).ok(),
    ) && st
        .settings
        .text("tokenlon.publisher_url", at)
        .is_ok_and(|url| url == "https://publisher.tokenlon.im/rpc")
}

/// Настроен ли Clipper у площадки (сеть, адрес, пулы). Ошибок нет.
pub(super) fn clipper_configured(st: &AppState, venue: &str) -> bool {
    let at = crate::settings::read::At {
        venue: Some(venue),
        coin: None,
    };
    st.settings
        .integer("dex.evm_chain_id", at)
        .is_ok_and(|chain| chain > 0)
        && st
            .settings
            .text("clipper.base_url", at)
            .is_ok_and(|url| !url.is_empty())
        && st
            .settings
            .get_exact(
                "clipper.pools",
                &crate::settings::scope::Scope::Venue(venue.into()),
            )
            .is_some_and(|v| v.as_array().is_some_and(|rows| !rows.is_empty()))
}
