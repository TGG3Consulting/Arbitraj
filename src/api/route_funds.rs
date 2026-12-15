//! Файл: api/route_funds.rs
//! Что делает: решение 528 — паузы направлений «ждёт пополнения» биржи покупки (core/route_funds.rs): список и кнопка
//! «Снять паузу» на «Живом экране» (окно монеты, ui/src/components/LiveCoinModal.svelte). Снятие — запись Info в
//! журнал core.route_funds «снято человеком».
//! Кто вызывает: интерфейс.
//! От чего зависит: api/state.rs, core/route_funds.rs, журнал.
//! Настройки: нет.
//!
//! GET  /api/route_funds          — [{venue, since, dirs}]
//! POST /api/route_funds/release  — {venue} → {released: число направлений}

use axum::Json;
use axum::extract::State;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::core::types::VenueId;
use crate::storage::journal::Level;

use super::state::{ApiError, AppState};

/// Тело кнопки: биржа покупки.
#[derive(Deserialize)]
pub struct Release {
    pub venue: String,
}

/// Список пауз. Возвращает: [{venue, since, dirs}]. Ошибок нет.
pub async fn list(State(_st): State<AppState>) -> Json<Value> {
    let rows: Vec<Value> = crate::core::route_funds::list()
        .into_iter()
        .map(|(v, since, dirs)| json!({"venue": v.0, "since": since, "dirs": dirs}))
        .collect();
    Json(Value::Array(rows))
}

/// «Снять паузу». Принимает: {venue}. Возвращает: {released}. Ошибки: 400 — пустая биржа.
pub async fn release(
    State(st): State<AppState>,
    Json(b): Json<Release>,
) -> Result<Json<Value>, ApiError> {
    if b.venue.trim().is_empty() {
        return Err(ApiError::bad("не указана биржа"));
    }
    let n = crate::core::route_funds::release(&VenueId(b.venue.clone()));
    let text = format!(
        "Пауза «ждёт пополнения {}» снята человеком (интерфейс), направлений: {n}",
        b.venue
    );
    st.core
        .inner
        .deps
        .log(Level::Info, "core.route_funds", Some(&b.venue), text, None)
        .await;
    Ok(Json(json!({ "released": n })))
}
