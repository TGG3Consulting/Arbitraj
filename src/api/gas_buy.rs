//! Файл: api/gas_buy.rs
//! Что делает: решение 497 (spec-T Б) — «Купить газ» на экране «Кошельки DEX»: кошельки с нехваткой газа на отмену
//! застрявшей транзакции (есть / нужно, монета газа), биржи кнопки «Купить газ» (маппинг кошелька; DEX ↔ DEX — все
//! биржи) и ход покупки (проверка → покупка → куплено → вывод → зачислено / вывод отклонён). Покупка — POST
//! /api/manual/command {"action": {"BuyGas": {...}}} (та же команда ядра, что у Telegram), план до «Да» —
//! GET /api/gas-buy/plan.
//! Кто вызывает: интерфейс (components/GasBuy.svelte).
//! От чего зависит: core/queue_gas.rs, core/gas_buy.rs, core/gas_buy_plan.rs.
//! Настройки: нет.
//!
//! GET /api/gas-buy — [{dex, wallet, name, have, need, ticker, venues: [биржи], stage}]; кошельки с этапом «исход
//! неизвестен» — и без нехватки (аудит 4 N1, кнопка «Проверено, снять» — GasBuyChecked)
//! GET /api/gas-buy/plan?dex=&wallet=&cex=&usdt= — {qty, ticker, withdraw_fee, arrives} или 400 с причиной

use axum::Json;
use axum::extract::{Query, State};
use rust_decimal::Decimal;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::core::types::VenueId;

use super::state::{ApiError, AppState};

/// Кошельки с нехваткой газа. Ошибок нет.
pub async fn list(State(st): State<AppState>) -> Json<Value> {
    let core = &st.core;
    let rows: Vec<Value> = crate::core::queue_gas::shortages(core)
        .into_iter()
        .map(|(dex, wallet, have, need, ticker)| {
            let name = core.inner.deps.settings.accounts().wallet(&wallet).map_or_else(|| wallet.clone(), |w| w.name);
            let stage = crate::core::gas_buy::current(&wallet).map(|b| {
                json!({ "cex": b.cex.0, "text": crate::core::gas_buy::stage_text(&b.stage), "busy": b.busy })
            });
            json!({ "dex": dex, "venues": crate::core::queue_gas::buy_venues(core, &wallet), "wallet": wallet,
                "name": name, "have": have.normalize(), "need": need.normalize(), "ticker": ticker, "stage": stage })
        })
        .collect::<Vec<Value>>();
    // Аудит 4 N1: кошельки с покупкой или выводом газа с неизвестным исходом видны и без нехватки газа — для кнопки
    // «Проверено, снять».
    let mut rows = rows;
    for (wallet, b) in crate::core::gas_buy::unknown_all() {
        if rows.iter().any(|r| r["wallet"] == wallet.as_str()) {
            continue;
        }
        let name = core.inner.deps.settings.accounts().wallet(&wallet).map_or_else(|| wallet.clone(), |w| w.name);
        let stage = json!({ "cex": b.cex.0, "text": crate::core::gas_buy::stage_text(&b.stage), "busy": b.busy });
        rows.push(json!({ "dex": "", "venues": [], "wallet": wallet, "name": name, "have": null, "need": null,
            "ticker": "", "stage": stage }));
    }
    Json(Value::Array(rows))
}

/// Параметры плана.
#[derive(Deserialize)]
pub struct PlanQuery {
    dex: String,
    wallet: String,
    cex: String,
    usdt: Decimal,
}

/// План покупки до «Да». Ошибки: 400 — причина плана (данные биржи).
pub async fn plan(State(st): State<AppState>, Query(q): Query<PlanQuery>) -> Result<Json<Value>, ApiError> {
    let p = crate::core::gas_buy_plan::plan(&st.core, &VenueId(q.dex), &q.wallet, &VenueId(q.cex), q.usdt)
        .await
        .map_err(ApiError::bad)?;
    Ok(Json(json!({ "qty": p.qty.normalize(), "ticker": p.ticker, "withdraw_fee": p.withdraw_fee.normalize(),
        "arrives": p.arrives.normalize(), "name": p.name })))
}
