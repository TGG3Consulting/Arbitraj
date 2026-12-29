//! Файл: settings/venue_quotes.rs
//! Что делает: решение 770 — одна точка чтения основных валют биржи. Пока список у каждой биржи из одной валюты —
//! venue.quote_asset; список venue.quote_list добавит пакет П1.1, читатели не изменятся.
//! - base — основная валюта площадки (валюта записей без подписи);
//! - own — она же, если задана у самой площадки;
//! - list — все валюты биржи, основная первой;
//! - tag — подпись валюты пары (Cash) по тикеру: единственное место, где создаётся Cash::Named.
//!
//! Прямое чтение venue.quote_asset остаётся у адаптеров DEX и в местах списка сторожа tests/quote_asset_reads_guard_770.rs.
//! Кто вызывает: ядро, отчёты, прогон, Ctx::quote_asset адаптеров бирж. От чего зависит: settings/{store, read}.rs, core/types.
//! Настройки: venue.quote_asset [площадка] — только чтение.

use crate::core::types::{Cash, VenueId};
use crate::gateway::errors::GatewayError;

use super::read::At;
use super::scope::Scope;
use super::store::Store;

/// Имя настройки основной валюты.
pub const KEY: &str = "venue.quote_asset";

/// Основная валюта площадки. Принимает: хранилище, площадку. Возвращает: тикер. Ошибки: NotConfigured — не задана; Internal.
pub fn base(s: &Store, at: At) -> Result<String, GatewayError> {
    s.text(KEY, at)
}

/// Основная валюта, заданная у самой площадки, без отката на всю систему. None — у площадки не задана. Ошибок нет.
pub fn own(s: &Store, venue: &VenueId) -> Option<String> {
    let v = s.get_exact(KEY, &Scope::Venue(venue.0.clone()))?;
    v.as_str().map(str::to_string)
}

/// Все валюты биржи, основная первой. Принимает: хранилище, площадку. Ошибки: как у base.
pub fn list(s: &Store, at: At) -> Result<Vec<String>, GatewayError> {
    Ok(vec![base(s, at)?])
}

/// Подпись валюты пары: основная — Base, другая валюта списка — Named. Принимает: хранилище, площадку, тикер.
/// Ошибки: текст — валюта не задана или её нет в списке биржи.
pub fn tag(s: &Store, at: At, ticker: &str) -> Result<Cash, String> {
    let all = list(s, at).map_err(|e| e.message)?;
    match all.iter().position(|q| q == ticker) {
        Some(0) => Ok(Cash::Base),
        Some(_) => Ok(Cash::Named(ticker.into())),
        None => Err(format!("{}: {ticker} — не основная валюта биржи ({})", at.venue.unwrap_or("площадка"), all.join(", "))),
    }
}
