//! Файл: core/quotes.rs
//! Что делает: решение 770 — деньги биржи для ядра. known — валюты, которые ядро считает деньгами этой биржи: её
//! список, без списка — одна основная; валюту сети и USDT рядом со списком добавит пакет П1.2, набор пар подписки (loaded) — П3.2.
//! report_drift — запись в журнал при запуске: у биржи был список валют, а после отката на прежнюю сборку её основную валюту сменили.
//! Кто вызывает: known — пока никто (П1.2, П3.2); report_drift — engine.rs start. От чего зависит: settings/venue_quotes.rs, engine.rs.
//! Настройки: venue.quote_list, venue.quote_asset — через venue_quotes.rs.

use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::settings::scope::Scope;
use crate::settings::venue_quotes;
use crate::storage::journal::Level;

use super::engine::Core;

/// Деньги биржи, основная валюта первой. Принимает: ядро, биржу. Возвращает: тикеры; не задана — пусто. Ошибок нет.
pub fn known(core: &Core, v: &VenueId) -> Vec<String> {
    let at = At { venue: Some(&v.0), coin: None };
    venue_quotes::list(&core.inner.deps.settings, at).unwrap_or_default()
}

/// Что делает: по каждой бирже, чья venue.quote_asset не та, что в отметке venue.quote_base_fixed, — запись core.quote_base с обеими
/// валютами. Новые сделки такой биржи отказывает dirctx.rs с той же причиной. Принимает: ядро. Ошибок нет.
pub async fn report_drift(core: &Core) {
    let deps = &core.inner.deps;
    for (name, scope, _) in deps.settings.all() {
        if let (venue_quotes::FIXED, Scope::Venue(id)) = (name.as_str(), scope)
            && let Some(why) = venue_quotes::drift(&deps.settings, &id)
        {
            deps.log(Level::Error, "core.quote_base", Some(&id), why, None).await;
        }
    }
}
