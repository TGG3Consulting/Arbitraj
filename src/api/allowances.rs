//! Файл: api/allowances.rs
//! Что делает: решение 586 (TASKS №275, вариант 2 владельца) — экран «Разрешения» (pages/Allowances.svelte): по кошельку
//! площадки DEX список выданных разрешений, «проверить адрес» и отзыв неиспользуемого по подтверждению человека (оценка
//! → отправка, как api/borrower.rs). Из учёта сделок ядра — монеты кошелька (что могло получить разрешение и когда
//! монета последний раз шла в сделке) и незавершённые сделки, под которые отзывать нельзя (читаются на каждый запрос, у
//! отзыва — ещё раз перед отправкой). Сделки до решения 132 (без счёта) — кошелёк переноса (core/dex_account.rs of).
//! Кто вызывает: интерфейс. От чего зависит: api/{state, detached, wallets_dex, dex_executor}.rs, core (сделки, dex_account.rs,
//! restart_resolve.rs, credit_visible_watch.rs), gateway/allowances.rs (через Venue::allowances).
//! Настройки: нет.
//!
//! GET  /api/venues/{id}/allowances?wallet=W[&check=0x…] → AllowanceList (check — только этот получатель)
//! GET  /api/venues/{id}/allowances/revoke?wallet=W&kind=&token=&spender=&via= → RevokeQuote (ничего не отправляет)
//! POST /api/venues/{id}/allowances/revoke?wallet=W {kind, token, spender, via, max_gas_price_wei} → Revoked (запрет, нет
//!      предела цены газа или цена выше него — 400)

use alloy_primitives::Address;
use axum::Json;
use axum::extract::{Path, Query, State};
use serde::Deserialize;

use crate::core::chain;
use crate::core::deal::{Deal, Step};
use crate::core::types::{ChainId, VenueId};
use crate::gateway::allowances::{AllowanceList, AllowanceUse, Allowances, OpenDeals, RevokeQuote, RevokeReq, Revoked};
use crate::gateway::contract::Venue;

use super::dex_executor::WalletQuery;
use super::state::{ApiError, AppState};

/// Адрес для «проверить адрес».
#[derive(Deserialize)]
pub struct CheckQuery {
    pub check: Option<String>,
}

/// Сделка кошелька на площадке: счёт сделки, а у сделок без счёта (до решения 132) — кошелёк переноса `legacy`.
fn mine(d: &Deal, venue: &VenueId, wallet: &str, legacy: Option<&str>) -> bool {
    match &d.dex_account {
        Some(a) => a.0 == wallet,
        None => legacy == Some(wallet) && (&d.direction.buy_on == venue || &d.direction.sell_on == venue),
    }
}

/// Монеты сделок кошелька `wallet` на площадке `venue`: адрес, тикер, DEX и пулы маршрутов, последняя сделка.
/// Принимает: сделки ядра, площадку, кошелёк, кошелёк переноса. Возвращает: по монете одна запись. Ошибок нет.
pub fn uses(deals: &[Deal], venue: &VenueId, wallet: &str, legacy: Option<&str>) -> Vec<AllowanceUse> {
    let mut out: Vec<AllowanceUse> = Vec::new();
    for d in deals.iter().filter(|d| mine(d, venue, wallet, legacy)) {
        for t in d.buy.iter().chain(d.sells.iter()).filter(|t| &t.request.venue == venue) {
            let asset = &t.request.asset;
            let Some(token) = asset.contract.or(d.direction.asset.contract) else {
                continue;
            };
            let i = match out.iter().position(|u| u.token == token) {
                Some(i) => i,
                None => {
                    out.push(AllowanceUse { token, ticker: asset.ticker.clone(), ..Default::default() });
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

/// Чьи сделки и что о них знает ядро: кошелёк экрана, кошелёк переноса, кошелёк строки биржи на этой площадке
/// (settings/accounts row_at: туда перегоняется застрявшая монета сделки биржа ↔ биржа, dex_account.rs for_relay),
/// продолжит ли бот сделку сам (выясняется после перезапуска, сторож зачисления).
pub struct Who<'a> {
    pub wallet: &'a str,
    pub legacy: Option<&'a str>,
    pub row: &'a dyn Fn(&VenueId) -> Option<String>,
    pub resumes: &'a dyn Fn(&str) -> bool,
    /// Сеть ли это площадки экрана (None — сеть по умолчанию); не определить — да, отзыв подождёт.
    pub net: &'a dyn Fn(Option<&ChainId>) -> bool,
}

/// Незавершённые сделки кошелька для запрета отзыва (allow/hold.rs). `auto` — сделка, которую бот ведёт сам и может
/// продать на площадке; `coins` — монеты всех незавершённых, и остановленных, и ждущих человека (монета ещё у бота, как
/// dex_account.rs open_deals_of). Шаги — полным match: новый шаг не пройдёт молча. Ошибок нет.
pub fn open(deals: &[Deal], venue: &VenueId, who: &Who<'_>) -> OpenDeals {
    let mut out = OpenDeals::default();
    for d in deals {
        let relay = || d.dex_account.is_none() && d.step == Step::Stuck && (who.row)(&d.at).as_deref() == Some(who.wallet);
        if !mine(d, venue, who.wallet, who.legacy) && !relay() {
            continue;
        }
        let dir = &d.direction;
        let here = [&dir.buy_on, &dir.sell_on, &d.at].contains(&venue) || d.transit_to.as_ref() == Some(venue);
        let auto = match d.step {
            Step::Closed | Step::TakenOver => continue,
            Step::Buying | Step::Transfer | Step::Selling => here,
            // Застрявшую монету бот перегоняет на лучшую площадку сам — ею может стать и эта, если монета её сети.
            Step::Stuck => here || (who.net)(d.held_asset().chain.as_ref()),
            Step::Halted | Step::WaitingHuman => here && (who.resumes)(&d.id),
        };
        if auto {
            out.auto.get_or_insert_with(|| d.id.clone());
        }
        let position = d.position_asset.as_ref().and_then(|a| a.contract);
        out.coins.extend([dir.asset.contract, position].into_iter().flatten().map(|t| (t, d.id.clone())));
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

/// Незавершённые сделки на момент вызова. Ошибок нет.
fn open_now(st: &AppState, id: &str, w: &WalletQuery) -> OpenDeals {
    let acc = st.settings.accounts();
    let legacy = acc.legacy();
    let (venue, dexes) = (VenueId(id.into()), chain::dexes(&st.core));
    let who = Who {
        wallet: w.wallet.as_deref().unwrap_or_default(),
        legacy: legacy.as_deref(),
        row: &|cex: &VenueId| acc.row_at(&cex.0, id),
        resumes: &|deal: &str| crate::core::restart_resolve::resolving(deal) || crate::core::credit_visible_watch::armed(deal),
        net: &|c: Option<&ChainId>| !matches!(chain::dex_of(&st.settings, &dexes, c), Ok(v) if v != venue),
    };
    open(&crate::core::dex_account::unfinished(&st.core), &venue, &who)
}

/// Что делает: список выданных разрешений кошелька (или одного адреса — check). Ошибки: 400 — кошелёк не выбран, не DEX,
/// check не адрес; 502 — узел, настройки.
pub async fn list(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
    Query(c): Query<CheckQuery>,
) -> Result<Json<AllowanceList>, ApiError> {
    let check = match c.check.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(s) => match s.parse::<Address>() {
            Ok(a) if !a.is_zero() => Some(a),
            _ => return Err(ApiError::bad(format!("«{s}» — не адрес (нужно 0x и 40 шестнадцатеричных знаков)"))),
        },
        None => None,
    };
    let v = venue(&st, &id, &w).await?;
    let legacy = st.settings.accounts().legacy();
    let u = uses(&st.core.deals(), &VenueId(id.clone()), w.wallet.as_deref().unwrap_or_default(), legacy.as_deref());
    of(v.as_ref())?.list(u, open_now(&st, &id, &w), check).await.map(Json).map_err(ApiError::gateway)
}

/// Что делает: оценка отзыва (окно подтверждения). Ошибки: 400 — запрет, не DEX; 502 — узел.
pub async fn quote(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
    Query(r): Query<RevokeReq>,
) -> Result<Json<RevokeQuote>, ApiError> {
    let v = venue(&st, &id, &w).await?;
    of(v.as_ref())?.revoke_quote(r, &|| open_now(&st, &id, &w)).await.map(Json).map_err(ApiError::gateway)
}

/// Что делает: отзыв по подтверждению человека; закрытая вкладка не оставит его без записи в журнале (detached.rs). Ошибки: 400 — запрет, не DEX; 502 — отправка, узел.
pub async fn revoke(
    State(st): State<AppState>,
    Path(id): Path<String>,
    Query(w): Query<WalletQuery>,
    Json(r): Json<RevokeReq>,
) -> Result<Json<Revoked>, ApiError> {
    super::detached::run(async move {
        let v = venue(&st, &id, &w).await?;
        of(v.as_ref())?.revoke(r, &|| open_now(&st, &id, &w)).await.map(Json).map_err(ApiError::gateway)
    })
    .await
}
