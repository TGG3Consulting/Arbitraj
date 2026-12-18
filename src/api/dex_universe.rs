//! Файл: api/dex_universe.rs
//! Что делает: решения 563, 564, 572 (этап 7 DEX ↔ DEX) — экран «DEX ↔ DEX: вселенная»: состояние службы вселенной
//! пулов площадки (засеяно из рынка / своих, по видам — источник, место чтения, найдено; предотбор — подключено, спит,
//! не оценено, не оценивается; пробуждения — разбужено, wake_dropped, wake_waiting; голова своя или общая; причина, если
//! служба не работает) и итог последнего прохода поиска кругов (число кругов, отобрано, отрезано пределами перебора —
//! те же строки, что журнал core.cycle_scan). Данные — только через шлюз (контракт адаптера), к адаптеру напрямую api
//! не ходит; только чтение.
//!
//! GET  /api/venues/{id}/dex-universe → {state: <dex_universe_state>, tally: [[строка, данные]…]};
//! POST /api/check/lenders/{id}       → [ConnectionCheck…] — «Проверить подключение» кредиторов dex_dex.lenders (суд С-7-1,
//!      Б2; шлюз check_lenders — только чтение: код, вид, комиссия, доступно по якорю);
//! 400 — площадка не DEX (NotApplicable); 404 — площадка не подключена; 502 — узел / строка настройки не разобралась.
//!
//! Кто вызывает: интерфейс (ui/src/components/DexUniverse.svelte).
//! От чего зависит: api/state.rs, gateway/registry.rs, gateway/contract.rs (dex_universe_state, dex_cycle_tally,
//! check_lenders).
//! Настройки: нет (dex_dex.* — обычным PUT /api/settings).

use axum::Json;
use axum::extract::{Path, State};
use serde_json::{Value, json};

use crate::core::types::VenueId;
use crate::gateway::contract::ConnectionCheck;

use super::state::{ApiError, AppState};

/// Состояние вселенной и итог прохода циклов площадки. Принимает: id площадки. Ошибки: 400 — не DEX; 404 — не подключена.
pub async fn state(
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let venue = st
        .registry
        .get(&VenueId(id))
        .await
        .map_err(ApiError::gateway)?;
    let state = venue
        .dex_universe_state()
        .await
        .map_err(ApiError::gateway)?;
    let tally = venue.dex_cycle_tally();
    Ok(Json(json!({ "state": state, "tally": tally })))
}

/// «Проверить подключение» кредиторов площадки. Принимает: id площадки. Возвращает: строку на кредитора.
/// Ошибки: 400 — не DEX; 404 — не подключена; 502 — узел, строка настройки.
pub async fn lenders(
    State(st): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Vec<ConnectionCheck>>, ApiError> {
    let venue = st
        .registry
        .get(&VenueId(id))
        .await
        .map_err(ApiError::gateway)?;
    venue.check_lenders().await.map(Json).map_err(ApiError::gateway)
}
