//! Файл: api/modules.rs
//! Что делает: решение 610 — размещение модулей рынка кошельком бота для интерфейса (components/BotModuleDeploy.svelte):
//! оценка (ничего не отправляет), размещение по подтверждению человека, запись модуля, уже стоящего в сети.
//! Кто вызывает: интерфейс. От чего зависит: api/{state, detached, wallets_dex, dex_executor}.rs, gateway/modules.rs (через
//! Venue::modules). Настройки: нет.
//!
//! GET  /api/venues/{id}/module?wallet=W&dex=D → ModuleQuote
//! POST /api/venues/{id}/module?wallet=W {dex, sha256, max_gas_price_wei} → ModulePlaced (отказ — 400 с именем настройки)
//! PUT  /api/venues/{id}/module?wallet=W {dex, address} → ModulePlaced (код по адресу сверен и записан)
//! GET  /api/venues/{id}/module/reserve?wallet=W&dex=D → ModuleReserve (решение 704: запас ETH модуля EtherVista)
//! POST /api/venues/{id}/module/reserve?wallet=W {dex, amount_wei, take, max_gas_price_wei} → ModulePlaced

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;

use crate::gateway::contract::Venue;
use crate::gateway::modules::{ModuleDeployReq, ModulePlaced, ModuleQuote, ModuleReserve, ModuleReserveReq, Modules};

use super::detached;
use super::dex_executor::WalletQuery;
use super::state::{ApiError, AppState};

/// DEX, чей модуль размещается (id области «DEX»).
#[derive(Deserialize)]
pub struct DexQuery {
    pub dex: String,
}

/// Модуль, уже стоящий в сети.
#[derive(Deserialize)]
pub struct RecordReq {
    pub dex: String,
    pub address: String,
}

/// Адаптер площадки для кошелька. Ошибки: 400 — кошелёк не выбран; 404 — площадка не подключена.
async fn venue(st: &AppState, id: &str, w: &WalletQuery) -> Result<Arc<dyn Venue>, ApiError> {
    if w.wallet.as_deref().is_none_or(str::is_empty) {
        return Err(ApiError::bad("не выбран кошелёк (wallet)"));
    }
    super::wallets_dex::venue_as(st, id, w.wallet.as_deref()).await.map_err(ApiError::gateway)
}

fn of(v: &dyn Venue) -> Result<&dyn Modules, ApiError> {
    v.modules().ok_or_else(|| ApiError::bad("у площадки нет модулей рынка (не DEX)"))
}

/// Что делает: оценка размещения. Ошибки: 400 — отказ (вид, сеть, настройка), не DEX; 502 — узел.
pub async fn quote(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
    Query(d): Query<DexQuery>,
) -> Result<Json<ModuleQuote>, ApiError> {
    let v = venue(&st, &id, &w).await?;
    of(v.as_ref())?.quote(&d.dex).await.map(Json).map_err(ApiError::gateway)
}

/// Что делает: размещение по подтверждению человека; закрытая вкладка его не прерывает (detached.rs). Ошибки: как quote; 400 — нет sha256; 502 — отправка.
pub async fn deploy(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
    Json(r): Json<ModuleDeployReq>,
) -> Result<Json<ModulePlaced>, ApiError> {
    if r.sha256.trim().is_empty() {
        return Err(ApiError::bad("нет sha256 подтверждённых данных транзакции"));
    }
    detached::run(async move {
        let v = venue(&st, &id, &w).await?;
        of(v.as_ref())?.deploy(r).await.map(Json).map_err(ApiError::gateway)
    })
    .await
}

/// Что делает: запас ETH модуля. Ошибки: 400 — у модуля нет запаса, не DEX; 502 — узел.
pub async fn reserve(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
    Query(d): Query<DexQuery>,
) -> Result<Json<ModuleReserve>, ApiError> {
    let v = venue(&st, &id, &w).await?;
    of(v.as_ref())?.reserve(&d.dex).await.map(Json).map_err(ApiError::gateway)
}

/// Что делает: внести или забрать запас по подтверждению человека; закрытая вкладка не прерывает. Ошибки: как reserve; 502 — отправка.
pub async fn move_reserve(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
    Json(r): Json<ModuleReserveReq>,
) -> Result<Json<ModulePlaced>, ApiError> {
    detached::run(async move {
        let v = venue(&st, &id, &w).await?;
        of(v.as_ref())?.move_reserve(r).await.map(Json).map_err(ApiError::gateway)
    })
    .await
}

/// Что делает: сверка и запись модуля по адресу. Ошибки: 400 — не адрес, отказ; 502 — код не тот, узел.
pub async fn record(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
    Json(r): Json<RecordReq>,
) -> Result<Json<ModulePlaced>, ApiError> {
    let address = r.address.trim().parse().map_err(|_| ApiError::bad(format!("«{}» — не адрес", r.address)))?;
    let v = venue(&st, &id, &w).await?;
    of(v.as_ref())?.record(&r.dex, address).await.map(Json).map_err(ApiError::gateway)
}
