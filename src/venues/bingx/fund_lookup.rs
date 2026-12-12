//! Файл: venues/bingx/fund_lookup.rs
//! Что делает: решение 518 — поиск своего перевода fund → spot при неизвестном исходе в истории переводов. Своего ID у
//! запроса нет — признак (б) (gateway/fund_lookup.rs pick): fromAccount / toAccount, монета, сумма точно, timestamp в
//! окне [t0, сейчас], ровно одна запись, не привязанная к другой записи книги. Поля статуса у записи в документации нет
//! — запись истории считается проведённым переводом. Запрос — обычным rest::signed адаптера (его ограничители);
//! частота — venue.status_poll_ms (не чаще 2/с), ошибка — стоп поиска.
//! Кто вызывает: fund_move.rs (run_move), mod.rs (transfer_lookup контракта).
//! От чего зависит: rest.rs (ответ без {code, data} отдаётся целиком), num.rs, ctx.rs, gateway/fund_lookup.rs.
//! Настройки: нет.
//!
//! Официально — «Query Asset Transfer Records (new format)», GET /openApi/api/v3/asset/transferRecord, «Rate limit: 2/s
//! per UID» (https://github.com/BingX-API/api-ai-skills/blob/main/skills/spot-account/api-reference.md): fromAccount /
//! toAccount (fund, spot, …) или transferId, startTime, endTime, pageSize (≤ 100); ответ {total, rows} без обёртки;
//! rows[] {transferId, asset, amount, fromAccount, toAccount, timestamp}.

use reqwest::Method;

use crate::gateway::errors::GatewayResult;
use crate::gateway::fund_lookup::{Found, Row, TransferQuery, pick};

use super::ctx::Ctx;
use super::errors::Op;
use super::{num, rest};

/// Ищет перевод запроса. Принимает: запрос (from / to — fund / spot). Возвращает: итог pick. Ошибки: связь, лимит.
pub async fn lookup(ctx: &Ctx, q: TransferQuery) -> GatewayResult<Found> {
    let params = vec![
        ("fromAccount", q.from.clone()),
        ("toAccount", q.to.clone()),
        ("startTime", q.since_ms.to_string()),
        ("endTime", q.until_ms.to_string()),
        ("pageSize", "100".to_string()),
    ];
    let path = "/openApi/api/v3/asset/transferRecord";
    let d = rest::signed(ctx, Method::GET, path, params, Op::Other).await?;
    let mut rows = Vec::new();
    for r in d.get("rows").and_then(|v| v.as_array()).into_iter().flatten() {
        rows.push(Row {
            op_id: num::text_opt(r, "transferId").unwrap_or_default(),
            ticker: num::text_opt(r, "asset").unwrap_or_default(),
            amount: num::dec(r, "amount")?,
            at_ms: num::int(r, "timestamp")?,
            same_way: num::text_opt(r, "fromAccount").as_deref() == Some(q.from.as_str())
                && num::text_opt(r, "toAccount").as_deref() == Some(q.to.as_str()),
            failed: false,
            pending: false,
        });
    }
    Ok(pick(&q, &rows))
}
