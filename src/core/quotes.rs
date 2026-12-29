//! Файл: core/quotes.rs
//! Что делает: решение 770 — деньги биржи для ядра. known — валюты, которые ядро считает деньгами этой биржи: её
//! список, без списка — одна основная; валюту сети и USDT рядом со списком добавит пакет П1.2, набор пар подписки (loaded) — П3.2.
//! Кто вызывает: пока никто (П1.2, П3.2). От чего зависит: settings/venue_quotes.rs, engine.rs.
//! Настройки: venue.quote_list, venue.quote_asset — через venue_quotes.rs.

use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::settings::venue_quotes;

use super::engine::Core;

/// Деньги биржи, основная валюта первой. Принимает: ядро, биржу. Возвращает: тикеры; не задана — пусто. Ошибок нет.
pub fn known(core: &Core, v: &VenueId) -> Vec<String> {
    let at = At { venue: Some(&v.0), coin: None };
    venue_quotes::list(&core.inner.deps.settings, at).unwrap_or_default()
}
