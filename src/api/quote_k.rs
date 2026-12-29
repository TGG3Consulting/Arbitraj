//! Файл: api/quote_k.rs
//! Что делает: решение 770 (С11) — коэффициенты K для экрана настроек: у каждой биржи со списком валют — действующее число, прежнее, когда и
//! откуда получено, ручное ли; не получен или не обновлён — причина. Только чтение памяти ядра; число человека пишут настройки.
//! Кто вызывает: интерфейс (экран — пакет П1.3). От чего зависит: api/state.rs, core/cash_rate.rs, settings/venue_quotes.rs.
//! Настройки: venue.quote_k_manual, venue.quote_k_refresh_s — только показ.
//!
//! GET /api/quote_k — [{venue, manual, refresh_s, rates: [{cur, k, was, at, from, manual, why}]}]; k = null — K ещё нет

use std::collections::{BTreeMap, BTreeSet};

use axum::Json;
use axum::extract::State;
use serde_json::{Value, json};

use crate::core::Core;
use crate::core::types::VenueId;
use crate::settings::read::At;
use crate::settings::venue_quotes;

use super::state::AppState;

/// Ответ GET /api/quote_k. Ошибок нет.
pub async fn list(State(st): State<AppState>) -> Json<Value> {
    Json(Value::Array(rows(&st.core)))
}

/// Коэффициенты бирж: по биржам, валюты по алфавиту. Биржи без списка валют нет. Ошибок нет.
pub fn rows(core: &Core) -> Vec<Value> {
    let (all, whys) = (core.inner.cash_rates.all(), core.inner.cash_rates.whys());
    let mut rows: BTreeMap<&str, BTreeSet<&str>> = BTreeMap::new();
    for (v, m) in all.iter() {
        rows.entry(&v.0).or_default().extend(m.keys().map(String::as_str));
    }
    for (v, cur) in whys.keys() {
        rows.entry(v).or_default().insert(cur);
    }
    let s = &core.inner.deps.settings;
    let one = |(venue, curs): (&str, BTreeSet<&str>)| {
        let rate = |cur: &str| {
            let r = all.get(&VenueId(venue.into())).and_then(|m| m.get(cur));
            let why = whys.get(&(venue.to_string(), cur.to_string()));
            json!({"cur": cur, "k": r.map(|r| r.k), "was": r.and_then(|r| r.was), "at": r.map(|r| r.at), "from": r.map(|r| &r.from),
                   "manual": r.is_some_and(|r| r.manual), "why": why})
        };
        let rates: Vec<Value> = curs.into_iter().map(rate).collect();
        let at = At { venue: Some(venue), coin: None };
        json!({"venue": venue, "manual": venue_quotes::manual(s, venue), "refresh_s": venue_quotes::refresh_s(s, at), "rates": rates})
    };
    rows.into_iter().map(one).collect()
}
