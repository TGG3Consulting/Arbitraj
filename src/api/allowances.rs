//! Файл: api/allowances.rs
//! Что делает: решение 586 (TASKS №275, вариант 2 владельца) — экран «Разрешения» (pages/Allowances.svelte): по кошельку
//! площадки DEX список выданных разрешений и отзыв неиспользуемого по подтверждению человека (оценка → отправка, как
//! api/borrower.rs). Монеты сделок бота для списка (что могло получить разрешение и когда монета последний раз шла в
//! сделке) — из истории сделок ядра: сделки этого кошелька на этой площадке, DEX и пулы их маршрутов.
//! Кто вызывает: интерфейс. От чего зависит: api/{state, wallets_dex, dex_executor}.rs, core (сделки),
//! gateway/allowances.rs (через Venue::allowances).
//! Настройки: нет.
//!
//! GET  /api/venues/{id}/allowances?wallet=W → [AllowanceRow]
//! GET  /api/venues/{id}/allowances/revoke?wallet=W&kind=&token=&spender=&via= → RevokeQuote (ничего не отправляет)
//! POST /api/venues/{id}/allowances/revoke?wallet=W {kind, token, spender, via} → Revoked (используется — 400)

use axum::Json;
use axum::extract::{Path, Query, State};

use crate::core::deal::Deal;
use crate::core::types::VenueId;
use crate::gateway::allowances::{AllowanceRow, AllowanceUse, Allowances, RevokeQuote, RevokeReq, Revoked};
use crate::gateway::contract::Venue;

use super::dex_executor::WalletQuery;
use super::state::{ApiError, AppState};

/// Монеты сделок кошелька `wallet` на площадке `venue`: адрес, тикер, DEX и пулы маршрутов, последняя сделка.
/// Принимает: сделки ядра, площадку, кошелёк. Возвращает: по монете одна запись. Ошибок нет.
pub fn uses(deals: &[Deal], venue: &VenueId, wallet: &str) -> Vec<AllowanceUse> {
    let mut out: Vec<AllowanceUse> = Vec::new();
    for d in deals.iter().filter(|d| d.dex_account.as_ref().is_some_and(|a| a.0 == wallet)) {
        let Some(token) = d.direction.asset.contract else {
            continue;
        };
        for t in d.buy.iter().chain(d.sells.iter()).filter(|t| &t.request.venue == venue) {
            let i = match out.iter().position(|u| u.token == token) {
                Some(i) => i,
                None => {
                    out.push(AllowanceUse { token, ticker: d.direction.asset.ticker.clone(), ..Default::default() });
                    out.len() - 1
                }
            };
            let u = &mut out[i];
            u.last = u.last.max(Some(t.finished_at));
            for h in t.request.route.iter().flat_map(|r| r.legs.iter()).flat_map(|l| l.hops.iter()) {
                if !u.dex.contains(&h.family) {
                    u.dex.push(h.family.clone());
                }
                let pool = h.pool.address();
                if !u.pools.contains(&pool) {
                    u.pools.push(pool);
                }
            }
        }
    }
    out
}

async fn venue(st: &AppState, id: &str, w: &WalletQuery) -> Result<std::sync::Arc<dyn Venue>, ApiError> {
    if w.wallet.as_deref().is_none_or(str::is_empty) {
        return Err(ApiError::bad("не выбран кошелёк (wallet)"));
    }
    super::wallets_dex::venue_as(st, id, w.wallet.as_deref()).await.map_err(ApiError::gateway)
}

fn of(v: &dyn Venue) -> Result<&dyn Allowances, ApiError> {
    v.allowances().ok_or_else(|| ApiError::bad("у площадки нет разрешений кошелька (не DEX)"))
}

/// Что делает: список выданных разрешений кошелька. Ошибки: 400 — кошелёк не выбран, не DEX; 502 — узел, настройки.
pub async fn list(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
) -> Result<Json<Vec<AllowanceRow>>, ApiError> {
    let v = venue(&st, &id, &w).await?;
    let u = uses(&st.core.deals(), &VenueId(id.clone()), w.wallet.as_deref().unwrap_or_default());
    of(v.as_ref())?.list(u).await.map(Json).map_err(ApiError::gateway)
}

/// Что делает: оценка отзыва (окно подтверждения). Ошибки: 400 — используется, не DEX; 502 — узел.
pub async fn quote(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
    Query(r): Query<RevokeReq>,
) -> Result<Json<RevokeQuote>, ApiError> {
    let v = venue(&st, &id, &w).await?;
    of(v.as_ref())?.revoke_quote(r).await.map(Json).map_err(ApiError::gateway)
}

/// Что делает: отзыв по подтверждению человека. Ошибки: 400 — используется, не DEX; 502 — отправка, узел.
pub async fn revoke(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
    Json(r): Json<RevokeReq>,
) -> Result<Json<Revoked>, ApiError> {
    let v = venue(&st, &id, &w).await?;
    of(v.as_ref())?.revoke(r).await.map(Json).map_err(ApiError::gateway)
}
