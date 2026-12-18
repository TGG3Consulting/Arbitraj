//! Файл: venues/phemex/fund_lookup.rs
//! Что делает: решение 518 — поиск своего перевода между кошельками (CONTRACT → SPOT) при неизвестном исходе в истории
//! переводов. Своего ID у перевода нет — признак (б) (gateway/fund_lookup.rs pick): fromAccType / toAccType, монета,
//! сумма точно, requestTime в окне, ровно одна запись. Запрос — обычным rest::signed адаптера; частота —
//! venue.status_poll_ms (лимит эндпоинта в документации не указан), ошибка — стоп поиска.
//! Кто вызывает: fund_move.rs (run_move), mod.rs (transfer_lookup контракта).
//! От чего зависит: rest.rs, num.rs, ctx.rs, gateway/fund_lookup.rs.
//! Настройки: нет.
//!
//! Официально:
//! - «Query account wallet transfer history» GET /wallets/account/transfer
//!   (https://phemex-docs.github.io/#query-account-wallet-transfer-history): currency, start, end (мс), pageNum,
//!   pageSize (≤ 20); data {total, rows[] {fromAccType, toAccType, currency, amount, status, requestTime}}.
//! - «Transfer Status»: 3 Rejected, 6 Got error and wait for recovery, 10 Success, 11 Failed, others Under processing
//!   (официальный репозиторий документации github.com/phemex/phemex-api-docs, Public-Transfer-API-en.md).

use reqwest::Method;

use crate::gateway::errors::GatewayResult;
use crate::gateway::fund_lookup::{Found, Row, TransferQuery, pick};

use super::ctx::Ctx;
use super::errors::Op;
use super::{num, rest};

/// Ищет перевод запроса. Принимает: запрос (from / to — fromAccType / toAccType). Возвращает: итог pick.
/// Ошибки: связь, коды Phemex, формат.
pub async fn lookup(ctx: &Ctx, q: TransferQuery) -> GatewayResult<Found> {
    let params = vec![
        ("currency", q.ticker.clone()),
        ("start", q.since_ms.to_string()),
        ("end", q.until_ms.to_string()),
        ("pageSize", "20".to_string()),
    ];
    let d = rest::signed(ctx, Method::GET, "/wallets/account/transfer", params, None, Op::Other).await?;
    let mut rows = Vec::new();
    for r in d.get("rows").and_then(|v| v.as_array()).into_iter().flatten() {
        let status = num::text_opt(r, "status").unwrap_or_default();
        rows.push(Row {
            op_id: format!("{}:{}", num::text_opt(r, "requestKey").unwrap_or_default(), num::text_opt(r, "requestTime").unwrap_or_default()),
            ticker: num::text_opt(r, "currency").unwrap_or_default(),
            amount: num::dec(r, "amount")?,
            at_ms: i64::try_from(num::int(r, "requestTime")?).unwrap_or(i64::MAX),
            same_way: num::text_opt(r, "fromAccType").as_deref() == Some(q.from.as_str())
                && num::text_opt(r, "toAccType").as_deref() == Some(q.to.as_str()),
            failed: status == "3" || status == "11",
            pending: status != "10",
        });
    }
    Ok(pick(&q, &rows))
}
