//! Файл: api/borrower.rs
//! Что делает: решение 566 (проект 4.5, Б3, 13) — заёмщик FlashCycle кошелька для интерфейса (окно BorrowerDeploy.svelte,
//! экран «Маппинг кошельков»): оценка и развёртывание по подтверждению человека (как api/dex_executor.rs), «Проверить
//! подключение», запись / снятие адреса вручную (адрес без сверки — не допущен; сверка — кнопкой проверки).
//! Сборка, отправка и сверка — у адаптера (шлюз dex_borrower_quote / dex_borrower_deploy / check_borrower); запись —
//! settings/accounts/edit_flash.rs (Б3: кошелёк, привязанный к строке не DEX ↔ DEX, заёмщика не получает).
//! Кто вызывает: интерфейс (components/BorrowerDeploy.svelte).
//! От чего зависит: api/{state, detached, wallets_dex}.rs, gateway (Venue), settings/accounts (set_borrower).
//! Настройки: нет.
//!
//! GET  /api/venues/{id}/borrower/quote?wallet=W → ExecutorDeployQuote (ничего не отправляет; warning — причина запрета)
//! POST /api/venues/{id}/borrower/deploy?wallet=W {sha256, wnative} → ExecutorDeployed (запрет — 400 NotApplicable)
//! POST /api/check/borrower/{id}?wallet=W → ConnectionCheck
//! PUT  /api/wallets/{id}/borrower {venue, address|null} → запись кошелька; Б3 и «нет кошелька» — 400

use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;

use crate::core::types::{ExecutorDeployQuote, ExecutorDeployed};
use crate::gateway::contract::ConnectionCheck;
use crate::settings::accounts::Wallet;

use super::dex_executor::WalletQuery;
use super::state::{ApiError, AppState};

/// Тело подтверждения развёртывания.
#[derive(Deserialize)]
pub struct DeployReq {
    pub sha256: String,
    pub wnative: Option<String>,
}

/// Тело ручной записи.
#[derive(Deserialize)]
pub struct SetReq {
    pub venue: String,
    pub address: Option<String>,
}

/// Что делает: оценка развёртывания заёмщика. Ошибки: 400 — не DEX; 404 — площадка не подключена; 502 — сбой.
pub async fn quote(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
) -> Result<Json<ExecutorDeployQuote>, ApiError> {
    let v = super::wallets_dex::venue_as(&st, &id, w.wallet.as_deref()).await.map_err(ApiError::gateway)?;
    v.dex_borrower_quote().await.map(Json).map_err(ApiError::gateway)
}

/// Что делает: развёртывание заёмщика по подтверждению; закрытая вкладка его не прерывает (detached.rs). Ошибки: 400 — пустой sha256, wnative не адрес, запрет (Б3,
/// записи); 502 — хеш / обёртка не те (QuoteMismatch), сбой отправки.
pub async fn deploy(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
    Json(b): Json<DeployReq>,
) -> Result<Json<ExecutorDeployed>, ApiError> {
    if b.sha256.trim().is_empty() {
        return Err(ApiError::bad("нет sha256 подтверждённого кода"));
    }
    let wnative = b
        .wnative
        .as_deref()
        .and_then(|s| s.trim().parse().ok())
        .ok_or_else(|| ApiError::bad("нет адреса обёртки (wnative) из подтверждённой оценки"))?;
    super::detached::run(async move {
        let v = super::wallets_dex::venue_as(&st, &id, w.wallet.as_deref()).await.map_err(ApiError::gateway)?;
        v.dex_borrower_deploy(b.sha256.trim().to_string(), wnative).await.map(Json).map_err(ApiError::gateway)
    })
    .await
}

/// Что делает: «Проверить подключение» заёмщика кошелька. Ошибок нет: причина — в details.
pub async fn check(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
) -> Json<ConnectionCheck> {
    let res = match super::wallets_dex::venue_as(&st, &id, w.wallet.as_deref()).await {
        Ok(v) => v.check_borrower().await.unwrap_or_else(|e| ConnectionCheck { ok: false, details: e.message }),
        Err(e) => ConnectionCheck { ok: false, details: e.message },
    };
    Json(res)
}

/// Что делает: записать (адрес) или снять (null) заёмщика кошелька на площадке вручную. Возвращает: запись кошелька.
/// Ошибки: 400 — нет кошелька, Б3, адрес не адрес; 500 — база.
pub async fn set(
    State(st): State<AppState>,
    Path(wallet): Path<String>,
    Json(b): Json<SetReq>,
) -> Result<Json<Wallet>, ApiError> {
    let addr = match b.address.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(a) => Some(
            a.parse::<alloy_primitives::Address>()
                .map(|x| format!("{x:#x}"))
                .map_err(|_| ApiError::bad(format!("«{a}» — не адрес")))?,
        ),
        None => None,
    };
    st.settings
        .accounts()
        .set_borrower(&b.venue, &wallet, addr, "интерфейс")
        .await
        .map(Json)
        .map_err(|e| ApiError::bad(e.to_string()))
}
