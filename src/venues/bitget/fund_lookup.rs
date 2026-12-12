//! Файл: venues/bitget/fund_lookup.rs
//! Что делает: решение 518 — поиск своего перевода spot ↔ p2p по своему clientOid (признак (а)) при неизвестном
//! исходе. Запрос — обычным rest::signed адаптера (его ограничители); частота — venue.status_poll_ms, ошибка — стоп.
//! Кто вызывает: fund_move.rs (run_move), mod.rs (transfer_lookup контракта).
//! От чего зависит: rest.rs, num.rs, ctx.rs, gateway/fund_lookup.rs.
//! Настройки: нет.
//!
//! Официально — Get Transfer Record, GET /api/v2/spot/account/transferRecords, «Frequency limit: 20 times/1s (User ID)»
//! (https://www.bitget.com/docs/catalog/classic-spot-account/classic-spot-account): coin*, fromType, startTime, endTime
//! («must not exceed 90 days»), clientOid («Order ID customized by user»), limit (до 500); data[] {coin, status
//! «Successful / Failed / Processing», toType, fromType, size, ts, clientOid, transferId}.

use reqwest::Method;

use crate::gateway::errors::GatewayResult;
use crate::gateway::fund_lookup::{Found, TransferQuery};

use super::ctx::Ctx;
use super::errors::Op;
use super::{num, rest};

/// Итог по clientOid: Successful — Done (transferId), Failed — Failed, Processing / нет — NotFound.
/// Ошибки: связь, лимит, коды Bitget.
pub async fn lookup(ctx: &Ctx, q: TransferQuery) -> GatewayResult<Found> {
    if q.client_id.is_empty() {
        return Ok(Found::NotFound);
    }
    let params = vec![
        ("coin", q.ticker.clone()),
        ("fromType", q.from.clone()),
        ("startTime", q.since_ms.to_string()),
        ("endTime", q.until_ms.to_string()),
        ("clientOid", q.client_id.clone()),
    ];
    let path = "/api/v2/spot/account/transferRecords";
    let d = rest::signed(ctx, Method::GET, path, params, None, Op::Other).await?;
    let Some(r) = d
        .as_array()
        .into_iter()
        .flatten()
        .find(|r| num::text_opt(r, "clientOid").as_deref() == Some(q.client_id.as_str()))
    else {
        return Ok(Found::NotFound);
    };
    Ok(match num::text_opt(r, "status").as_deref() {
        Some("Successful") => Found::Done { op_id: num::text_opt(r, "transferId").unwrap_or_else(|| q.client_id.clone()) },
        Some("Failed") => Found::Failed,
        _ => Found::NotFound,
    })
}
