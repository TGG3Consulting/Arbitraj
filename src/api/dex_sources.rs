//! Файл: api/dex_sources.rs
//! Что делает: ручная проверка внешних источников цены DEX — ключ источника и котировка (вынесено из api/dex.rs и
//! api/server.rs без смены адресов, Н9). Данные — только через контракт площадки (Venue).
//! Кто вызывает: api/server.rs (routes). От чего зависит: api/state.rs, gateway/{contract, source_quote}.rs.
//! Настройки: нет.
//!
//! POST /api/venues/{id}/dexalot/check-key, /api/venues/{id}/sources/{source}/check-key — ConnectionCheck
//! POST /api/venues/{id}/sources/{source}/quote — Preview; /api/venues/{id}/{source}/quote — прежний адрес
//! POST /api/wallets/{wallet}/tokenlon/{venue}/quote — Preview для кошелька

use axum::extract::{Path, State};
use axum::routing::post;
use axum::{Json, Router};

use crate::core::types::VenueId;

use super::state::{ApiError, AppState};

/// Маршруты этого файла. Ошибок нет.
pub fn routes() -> Router<AppState> {
    Router::new()
        .route("/api/venues/{id}/dexalot/check-key", post(dexalot_check_key))
        .route("/api/venues/{id}/sources/{source}/check-key", post(source_check_key))
        .route("/api/venues/{id}/sources/{source}/quote", post(source_quote))
        .route("/api/venues/{id}/{source}/quote", post(legacy_source_quote))
        .route("/api/wallets/{wallet}/tokenlon/{venue}/quote", post(tokenlon_quote))
}

/// Ручная проверка сохранённого ключа. Тело запроса и кошелёк не нужны.
pub async fn dexalot_check_key(
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<crate::gateway::contract::ConnectionCheck>, ApiError> {
    let venue = st
        .registry
        .get(&VenueId(id))
        .await
        .map_err(ApiError::gateway)?;
    venue
        .check_source_key("dexalot")
        .await
        .map(Json)
        .map_err(ApiError::gateway)
}

/// Решение 585 ч. 4: «Проверить подключение» ключа источника котировок (swaap, renegade). Принимает: id
/// площадки DEX, имя источника. Возвращает: ConnectionCheck. Ошибки: площадка не найдена, источник не этой площадки,
/// ключ не принят — текст причины.
pub async fn source_check_key(
    State(st): State<AppState>,
    Path((id, source)): Path<(String, String)>,
) -> Result<Json<crate::gateway::contract::ConnectionCheck>, ApiError> {
    let venue = st.registry.get(&VenueId(id)).await.map_err(ApiError::gateway)?;
    venue.check_source_key(&source).await.map(Json).map_err(ApiError::gateway)
}

/// Ручная диагностика источника через общий контракт площадки.
pub async fn source_quote(
    State(st): State<AppState>,
    Path((id, source)): Path<(String, String)>,
    Json(req): Json<crate::gateway::source_quote::Request>,
) -> Result<Json<crate::gateway::source_quote::Preview>, ApiError> {
    let venue = st
        .registry
        .get(&VenueId(id))
        .await
        .map_err(ApiError::gateway)?;
    venue
        .source_quote(&source, req)
        .await
        .map(Json)
        .map_err(ApiError::gateway)
}

/// Персональная котировка Tokenlon привязана к выбранному Ethereum-кошельку уже при запросе курса.
pub async fn tokenlon_quote(
    State(st): State<AppState>,
    Path((wallet, venue)): Path<(String, String)>,
    Json(req): Json<crate::gateway::source_quote::Request>,
) -> Result<Json<crate::gateway::source_quote::Preview>, ApiError> {
    if let Some(terms) = &req.firm
        && (terms.wallet != wallet || terms.allow_trade)
    {
        return Err(ApiError::bad(
            "Для просмотра выберите тот же кошелёк и запросите только расчёт",
        ));
    }
    let dex = super::wallets_dex::dex_for_at(&st, &wallet, Some(&venue)).await?;
    dex.source_quote("tokenlon", req)
        .await
        .map(Json)
        .map_err(ApiError::gateway)
}

/// Совместимость с прежними адресами ручной проверки в этой ветке.
pub async fn legacy_source_quote(
    st: State<AppState>,
    Path((id, source)): Path<(String, String)>,
    req: Json<crate::gateway::source_quote::Request>,
) -> Result<Json<serde_json::Value>, ApiError> {
    let Json(quote) = source_quote(st, Path((id, source)), req).await?;
    Ok(Json(quote.details))
}
