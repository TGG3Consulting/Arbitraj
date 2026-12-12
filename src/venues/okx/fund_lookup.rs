//! Файл: venues/okx/fund_lookup.rs
//! Что делает: решение 518 — поиск своего перевода Funding ↔ Trading при неизвестном исходе по своему clientId и
//! свободно на Funding (защита чужих денег перед выводом). Запросы — обычным REST адаптера (rest::get, его
//! ограничители); частота опроса — venue.status_poll_ms (не чаще лимита эндпоинта, см. ниже), ошибка — стоп поиска.
//! Кто вызывает: fund_move.rs (run_move), mod.rs (transfer_lookup контракта), transfers.rs (funding_free).
//! От чего зависит: rest.rs, num.rs, ctx.rs, all_balances.rs (funding), gateway/fund_lookup.rs.
//! Настройки: нет (окно и пауза — gateway/fund_book_run.rs search_of).
//!
//! Официально (https://www.okx.com/docs-v5/en/, «Funding Account → REST API»):
//! - «Get funds transfer state» GET /api/v5/asset/transfer-state — «Rate Limit: 10 requests per second», «Rate limit
//!   rule: User ID»; transId или clientId («Either transId or clientId is required»), type «0: transfer within
//!   account»; state «success pending failed».
//! - «Get balance» GET /api/v5/asset/balances (6 запросов/с) — ccy, availBal.

use rust_decimal::Decimal;

use crate::gateway::errors::GatewayResult;
use crate::gateway::fund_lookup::{Found, TransferQuery};

use super::ctx::Ctx;
use super::{num, rest};

/// Итог перевода по своему clientId (признак (а) решения 518): success — Done (transId), failed — Failed, pending /
/// нет записи — NotFound. Пустой clientId — NotFound (искать нечем). Принимает: запрос. Ошибки: связь, лимит, коды OKX.
pub async fn lookup(ctx: &Ctx, q: TransferQuery) -> GatewayResult<Found> {
    if q.client_id.is_empty() {
        return Ok(Found::NotFound);
    }
    let params = vec![("clientId", q.client_id.clone()), ("type", "0".to_string())];
    let d = rest::get(ctx, "/api/v5/asset/transfer-state", params).await?;
    let Some(r) = d.as_array().and_then(|a| a.first()) else {
        return Ok(Found::NotFound);
    };
    Ok(match num::text_opt(r, "state").as_deref() {
        Some("success") => Found::Done {
            op_id: num::text_opt(r, "transId").unwrap_or_else(|| format!("clientId {}", q.client_id)),
        },
        Some("failed") => Found::Failed,
        _ => Found::NotFound,
    })
}

/// Свободно на Funding по монете (availBal). Принимает: тикер. Возвращает: сумму (нет строки — 0).
/// Ошибки: связь, формат.
pub async fn funding_free(ctx: &Ctx, ticker: &str) -> GatewayResult<Decimal> {
    let d = rest::get(ctx, "/api/v5/asset/balances", vec![("ccy", ticker.to_string())]).await?;
    let acc = super::all_balances::funding(ctx, &d)?;
    Ok(acc.balances.iter().filter(|b| b.asset == ticker).map(|b| b.free).sum())
}
