//! Файл: api/quote_k.rs
//! Что делает: решение 770 (С11) — коэффициенты K для экрана настроек: у каждой биржи со списком валют — действующее число, прежнее, когда и
//! откуда получено, ручное ли; не получен или не обновлён — причина. Только чтение памяти ядра; число человека пишут настройки.
//! Кто вызывает: интерфейс (экран — пакет П1.3). От чего зависит: api/state.rs, core/{cash_rate, quotes, registry_sync}.rs, settings/venue_quotes.rs.
//! Настройки: venue.quote_k_manual, venue.quote_k_refresh_s — только показ.
//!
//! GET /api/quote_k — [{venue, manual, refresh_s, rates: [{cur, k, was, at, from, manual, why}]}]; k = null — K ещё нет

use axum::Json;
use axum::extract::State;
use serde_json::{Value, json};

use crate::core::types::VenueId;
use crate::core::{Core, quotes, registry_sync};
use crate::settings::read::At;
use crate::settings::venue_quotes;

use super::state::AppState;

/// Ответ GET /api/quote_k. Ошибок нет.
pub async fn list(State(st): State<AppState>) -> Json<Value> {
    Json(Value::Array(rows(&st.core)))
}

/// Коэффициенты бирж: по биржам, валюты по алфавиту — каждая, которой K нужен. Биржи без списка валют нет. Ошибок нет.
pub fn rows(core: &Core) -> Vec<Value> {
    let (all, whys) = (core.inner.cash_rates.all(), core.inner.cash_rates.whys());
    let s = &core.inner.deps.settings;
    let kinds = core.inner.kinds.read().unwrap_or_else(|p| p.into_inner()).clone();
    let mut venues: Vec<VenueId> = kinds.into_iter().map(|(v, _)| v).collect();
    venues.sort_by(|a, b| a.0.cmp(&b.0));
    let one = |venue: VenueId| {
        let mut need = quotes::need_k(core, &venue);
        need.sort();
        let rate = |cur: &String| {
            let r = all.get(&venue).and_then(|m| m.get(cur));
            let why = whys.get(&(venue.0.clone(), cur.clone())).cloned();
            // K нет или он старше своего срока, а задача ничего не сказала: пара обмена не подписана или биржа выключена. Число человека не стареет.
            let max = venue_quotes::refresh_s(s, At { venue: Some(&venue.0), coin: None });
            let late = r.is_none_or(|r| !r.manual && (chrono::Utc::now() - r.at).num_seconds() > max as i64);
            let why = why.or_else(|| {
                let wait = if registry_sync::enabled(core, &venue) { "ждём подписку на пару обмена" } else { "биржа выключена" };
                late.then(|| wait.to_string())
            });
            json!({"cur": cur, "k": r.map(|r| r.k), "was": r.and_then(|r| r.was), "at": r.map(|r| r.at), "from": r.map(|r| &r.from),
                   "manual": r.is_some_and(|r| r.manual), "why": why})
        };
        let rates: Vec<Value> = need.iter().map(rate).collect();
        let at = At { venue: Some(&venue.0), coin: None };
        (!rates.is_empty()).then(|| json!({"venue": venue.0, "manual": venue_quotes::manual(s, &venue.0), "refresh_s": venue_quotes::refresh_s(s, at), "rates": rates}))
    };
    venues.into_iter().filter_map(one).collect()
}
