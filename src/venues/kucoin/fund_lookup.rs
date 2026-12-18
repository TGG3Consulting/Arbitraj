//! Файл: venues/kucoin/fund_lookup.rs
//! Что делает: решение 518 — поиск своего перевода TRADE ↔ MAIN при неизвестном исходе в журнале счёта (Account
//! Ledgers). Свой clientOid журнал не отдаёт — признак (б) (gateway/fund_lookup.rs pick): запрос bizType TRANSFER,
//! direction in, монета; запись — accountType = счёт-получатель, сумма точно, createdAt в окне [t0, сейчас], ровно
//! одна, не привязанная к другой записи книги. Запись журнала — уже изменение баланса: найдена — перевод прошёл.
//! Запрос — обычным rest::signed адаптера (пул Management, вес 2); частота — venue.status_poll_ms, ошибка — стоп.
//! Кто вызывает: fund_move.rs (run_move), mod.rs (transfer_lookup контракта).
//! От чего зависит: rest.rs, num.rs, ctx.rs, reply.rs (Pool), gateway/fund_lookup.rs.
//! Настройки: нет (окно и пауза — gateway/fund_book_run.rs search_of).
//!
//! Официально — Get Account Ledgers - Spot/Margin, GET /api/v1/accounts/ledgers, api-rate-limit-pool Management,
//! weight 2 (https://www.kucoin.com/docs-new/rest/account-info/account-funding/get-account-ledgers-spot-margin;
//! параметры и поля — официальный OpenAPI SDK github.com/Kucoin/kucoin-universal-sdk spec/rest/api/
//! openapi-account-account.json): currency, direction «in, out», bizType «TRANSFER-transfer», startAt / endAt (мс;
//! «The start and end time range cannot exceed 24 hours»), pageSize 10–500; items {id, currency, amount, accountType
//! «MAIN, TRADE, MARGIN or CONTRACT», bizType, direction, createdAt}.

use reqwest::Method;

use crate::gateway::errors::GatewayResult;
use crate::gateway::fund_lookup::{Found, Row, TransferQuery, pick};

use super::ctx::Ctx;
use super::errors::Op;
use super::reply::Pool;
use super::{num, rest};

/// Окно запроса по документации — не больше 24 часов (мс).
const MAX_WINDOW_MS: i64 = 24 * 60 * 60 * 1000;
/// Наибольший pageSize по документации.
const PAGE: &str = "500";

/// Ищет перевод запроса. Принимает: запрос (to — счёт-получатель MAIN / TRADE). Возвращает: итог pick.
/// Ошибки: ключ, связь, лимит, формат.
pub async fn lookup(ctx: &Ctx, q: TransferQuery) -> GatewayResult<Found> {
    let end = q.until_ms.min(q.since_ms + MAX_WINDOW_MS);
    let params = vec![
        ("currency", q.ticker.clone()),
        ("direction", "in".to_string()),
        ("bizType", "TRANSFER".to_string()),
        ("startAt", q.since_ms.to_string()),
        ("endAt", end.to_string()),
        ("pageSize", PAGE.to_string()),
    ];
    let path = "/api/v1/accounts/ledgers";
    let data = rest::signed(ctx, Method::GET, path, params, None, Op::Other, Pool::Management).await?;
    let mut rows = Vec::new();
    for r in data.get("items").and_then(|v| v.as_array()).into_iter().flatten() {
        rows.push(Row {
            op_id: num::text_opt(r, "id").unwrap_or_default(),
            ticker: num::text_opt(r, "currency").unwrap_or_default(),
            amount: num::dec(r, "amount")?,
            at_ms: num::int(r, "createdAt")?,
            same_way: num::text_opt(r, "accountType").as_deref() == Some(q.to.as_str())
                && num::text_opt(r, "direction").as_deref() == Some("in"),
            failed: false,
            pending: false,
        });
    }
    Ok(pick(&q, &rows))
}
