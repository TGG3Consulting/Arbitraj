//! Файл: venues/binance/fund_lookup.rs
//! Что делает: решение 518 — поиск своего перевода Funding → Spot при неизвестном исходе в истории универсальных
//! переводов. Своего ID у перевода нет — признак (б) (gateway/fund_lookup.rs pick): type FUNDING_MAIN, монета, сумма
//! точно, время в окне [t0, сейчас], ровно одна запись, не привязанная к другой записи книги. Запрос — обычным
//! rest::signed адаптера (его ограничитель веса); частота — venue.status_poll_ms, ошибка — стоп поиска.
//! Кто вызывает: fund_move.rs (run_move), mod.rs (transfer_lookup контракта).
//! От чего зависит: rest.rs, num.rs, ctx.rs, gateway/fund_lookup.rs.
//! Настройки: нет (окно и пауза — gateway/fund_book_run.rs search_of).
//!
//! Официально — Query User Universal Transfer History (USER_DATA), GET /sapi/v1/asset/transfer, «Weight(IP): 1»
//! (https://developers.binance.com/docs/wallet/asset/query-user-universal-transfer): type (обязателен), startTime,
//! endTime, current, size («max 100»); ответ total, rows[] {asset, amount, type, status CONFIRMED / FAILED / PENDING,
//! tranId, timestamp}. FUNDING_MAIN — «Funding → Spot» (User Universal Transfer,
//! https://developers.binance.com/docs/wallet/asset/user-universal-transfer).

use reqwest::Method;

use crate::gateway::errors::GatewayResult;
use crate::gateway::fund_lookup::{Found, Row, TransferQuery, pick};

use super::ctx::Ctx;
use super::errors::Op;
use super::{num, rest};

/// Ищет перевод запроса. Принимает: запрос (from / to — части type: FUNDING / MAIN). Возвращает: итог pick.
/// Ошибки: ключ, связь, лимит, формат.
pub async fn lookup(ctx: &Ctx, q: TransferQuery) -> GatewayResult<Found> {
    let kind = format!("{}_{}", q.from, q.to);
    let p = vec![
        ("type", kind.clone()),
        ("startTime", q.since_ms.to_string()),
        ("endTime", q.until_ms.to_string()),
        ("size", "100".to_string()),
    ];
    let data = rest::signed(ctx, Method::GET, "/sapi/v1/asset/transfer", p, Op::Other).await?;
    let mut rows = Vec::new();
    for r in data.get("rows").and_then(|v| v.as_array()).into_iter().flatten() {
        let status = num::text_opt(r, "status").unwrap_or_default();
        rows.push(Row {
            op_id: num::text_opt(r, "tranId").unwrap_or_default(),
            ticker: num::text_opt(r, "asset").unwrap_or_default(),
            amount: num::dec(r, "amount")?,
            at_ms: num::int(r, "timestamp")?,
            same_way: num::text_opt(r, "type").as_deref() == Some(kind.as_str()),
            failed: status == "FAILED",
            pending: status == "PENDING",
        });
    }
    Ok(pick(&q, &rows))
}
