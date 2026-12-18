//! Файл: api/proceeds.rs
//! Что делает: решение 571 (этап 7, design 13) — блок «Копилка выручки» экрана циклов DEX ↔ DEX: копилки площадки по
//! (кошелёк, база) — сумма, оценка, состояние, причина «копится» (газ обмена, «окупится от»), резерв, последний обмен
//! (core/proceeds_view.rs); кнопки «Обменять сейчас» (флаг «новое» и толчок задачи циклов — обмен пойдёт в ближайшем
//! проходе без цикла: цикл приоритетнее, решение судьи Н18) и «Возобновить обмен выручки» (снять паузу обмена кошелька
//! после risk.max_errors_in_row неудач). Действия кнопок — в журнал core.proceeds.
//!
//! GET  /api/venues/{id}/proceeds                          → View (core/proceeds_view.rs)
//! POST /api/venues/{id}/proceeds/convert                  → View
//! POST /api/venues/{id}/proceeds/resume {wallet: "<id>"}  → View
//! 400 — площадка не DEX; 404 — площадка не подключена.
//!
//! Кто вызывает: интерфейс (ui/src/components/DexProceeds.svelte).
//! От чего зависит: api/state.rs, gateway/registry.rs (площадка есть и это DEX), core/proceeds_view.rs,
//! core/proceeds_convert.rs (kick, resume).
//! Настройки: нет своих (dex_dex.proceeds_token, dex_dex.convert_gas_max_pct — обычным PUT /api/settings).

use axum::Json;
use axum::extract::{Path, State};
use serde::Deserialize;

use crate::core::proceeds_view::{self, View};
use crate::core::types::VenueId;
use crate::gateway::contract::VenueKind;
use crate::storage::journal::Level;

use super::state::{ApiError, AppState};

/// Тело «Возобновить обмен выручки».
#[derive(Deserialize)]
pub struct ResumeBody {
    pub wallet: String,
}

/// Площадка подключена и это DEX. Ошибки: 404 — не подключена; 400 — не DEX.
async fn dex(st: &AppState, id: &str) -> Result<VenueId, ApiError> {
    let v = VenueId(id.to_string());
    let x = st.registry.get(&v).await.map_err(ApiError::gateway)?;
    if x.kind() != VenueKind::Dex {
        return Err(ApiError::bad(format!("{id}: копилка выручки только у площадки DEX")));
    }
    Ok(v)
}

/// Копилки площадки. Принимает: id площадки. Ошибки: как dex.
pub async fn get(State(st): State<AppState>, Path(id): Path<String>) -> Result<Json<View>, ApiError> {
    let v = dex(&st, &id).await?;
    Ok(Json(proceeds_view::view(&st.core, &v)))
}

/// «Обменять сейчас»: обмен пойдёт в ближайшем проходе без цикла. Принимает: id площадки. Ошибки: как dex.
pub async fn convert(State(st): State<AppState>, Path(id): Path<String>) -> Result<Json<View>, ApiError> {
    let v = dex(&st, &id).await?;
    crate::core::proceeds_convert::kick(&st.core, &v);
    let t = format!("Обмен выручки DEX ↔ DEX на {id}: «Обменять сейчас» (интерфейс) — в ближайшем проходе без цикла");
    st.core.inner.deps.log(Level::Info, "core.proceeds", Some(&id), t, None).await;
    Ok(Json(proceeds_view::view(&st.core, &v)))
}

/// «Возобновить обмен выручки» кошелька. Принимает: id площадки, {wallet}. Ошибки: как dex; 400 — кошелёк не в списке
/// «DEX ↔ DEX» площадки и без копилки.
pub async fn resume(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Json(b): Json<ResumeBody>,
) -> Result<Json<View>, ApiError> {
    let v = dex(&st, &id).await?;
    let known = crate::core::cycle_wallets::list(&st.core, &v).contains(&b.wallet)
        || proceeds_view::view(&st.core, &v).pots.iter().any(|p| p.wallet == b.wallet);
    if !known {
        return Err(ApiError::bad(format!("Кошелька «{}» нет в списке DEX ↔ DEX {id} и в копилках", b.wallet)));
    }
    crate::core::proceeds_convert::resume(&st.core, &v, &b.wallet);
    let t = format!("Обмен выручки DEX ↔ DEX на {id}: пауза обмена кошелька {} снята вручную (интерфейс)", b.wallet);
    st.core.inner.deps.log(Level::Info, "core.proceeds", Some(&id), t, None).await;
    Ok(Json(proceeds_view::view(&st.core, &v)))
}
