//! Файл: venues/bybit/fund_lookup.rs
//! Что делает: решение 518 — поиск своего перевода FUND → UNIFIED по своему transferId (признак (а)) при неизвестном
//! исходе (нет ответа, PENDING, STATUS_UNKNOWN). Запрос — обычным rest::get адаптера (его ограничители); частота —
//! venue.status_poll_ms, ошибка — стоп поиска.
//! Кто вызывает: fund_move.rs (run_move), mod.rs (transfer_lookup контракта).
//! От чего зависит: rest.rs, num.rs, ctx.rs, gateway/fund_lookup.rs.
//! Настройки: нет.
//!
//! Официально — Get Internal Transfer Records (https://bybit-exchange.github.io/docs/v5/asset/transfer/inter-transfer-list):
//! «HTTP Request GET /v5/asset/transfer/query-inter-transfer-list» (пример запроса на странице — другой путь
//! inter-transfer-list-query; путь HTTP Request подтверждён официальным SDK github.com/bybit-exchange/pybit
//! pybit/asset.py); transferId «UUID. Use the one you generated in createTransfer»; list[] {transferId, coin, amount,
//! fromAccountType, toAccountType, timestamp, status}; status — SUCCESS / FAILED / PENDING / STATUS_UNKNOWN
//! (Create Internal Transfer). Лимит на странице не указан.

use crate::gateway::errors::GatewayResult;
use crate::gateway::fund_lookup::{Found, TransferQuery};

use super::ctx::Ctx;
use super::errors::Op;
use super::{num, rest};

/// Итог по transferId: SUCCESS — Done, FAILED — Failed, иное / нет записи — NotFound. Ошибки: связь, лимит, коды.
pub async fn lookup(ctx: &Ctx, q: TransferQuery) -> GatewayResult<Found> {
    if q.client_id.is_empty() {
        return Ok(Found::NotFound);
    }
    let params = vec![("transferId", q.client_id.clone())];
    let d = rest::get(ctx, "/v5/asset/transfer/query-inter-transfer-list", params, Op::Other).await?;
    let list = d.get("list").and_then(|v| v.as_array());
    let Some(r) = list.into_iter().flatten().find(|r| num::text_opt(r, "transferId").as_deref() == Some(q.client_id.as_str())) else {
        return Ok(Found::NotFound);
    };
    Ok(match num::text_opt(r, "status").as_deref() {
        Some("SUCCESS") => Found::Done { op_id: q.client_id.clone() },
        Some("FAILED") => Found::Failed,
        _ => Found::NotFound,
    })
}
