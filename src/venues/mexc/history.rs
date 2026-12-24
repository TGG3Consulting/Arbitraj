//! Файл: venues/mexc/history.rs
//! Что делает: история выводов MEXC — запрос и поиск вывода в ней:
//! - list — последние 7 дней одним запросом (как раньше) или, для вывода старше, окнами по 7 дней от его времени; near — одно окно около известного времени;
//! - find — ID вывода по своему withdrawOrderId (решение 118);
//! - of_transfer, of_rows — решение 624: вывод по номеру перевода ядра, когда ни ID, ни withdrawOrderId не записаны: номер стоит в
//!   withdrawOrderId после «w» и 9 цифр метки (transfers.rs withdraw). Берётся, только если подходит ровно один вывод той же
//!   монеты, сети и суммы; два — исход выясняет человек.
//!
//! Кто вызывает: transfers.rs (вывод, статус), resolve.rs. От чего зависит: rest.rs, num.rs, transfers.rs, ctx.rs.
//! Настройки: нет.
//!
//! Официальная документация: GET /api/v3/capital/withdraw/history (вес 1)
//! https://www.mexc.com/api-docs/spot-v3/wallet-endpoints/withdraw-history-supporting-network — «default return the records of
//! the last 7 days»; startTime и endTime — разница не больше 7 дней; «can query 90 days data at most»; limit — «default:1000,
//! max:1000»; в ответе withdrawOrderId.

use reqwest::Method;
use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::{Transfer, TransferStatus, VenueId, WithdrawRequest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};

use super::ctx::Ctx;
use super::errors::{self, Op};
use super::transfers::{MAX_WITHDRAW_ORDER_ID, transfer_of, withdraw_state};
use super::{num, rest};

/// Пределы документации (шапка).
const LIMIT: &str = "1000";
const DAY_MS: i64 = 24 * 60 * 60 * 1000;
const WINDOW_MS: i64 = 7 * DAY_MS;
const DEPTH_MS: i64 = 90 * DAY_MS;
/// Начало withdrawOrderId до номера перевода: «w» и 9 цифр метки попытки.
const MARK: usize = 10;

/// Окна запроса [startTime, endTime]: пусто — хватает ответа по умолчанию (последние 7 дней). Принимает: время вывода, сейчас.
pub(super) fn windows(since: Option<i64>, now: i64) -> Vec<(i64, i64)> {
    let Some(since) = since.filter(|s| now - s >= WINDOW_MS) else {
        return vec![];
    };
    // День запаса: часы бота и биржи; старше 90 дней биржа не отдаёт.
    let mut start = (since - DAY_MS).max(now - DEPTH_MS + DAY_MS);
    let mut out = vec![];
    while start <= now {
        let end = (start + WINDOW_MS - 1).min(now);
        out.push((start, end));
        start = end + 1;
    }
    out
}

/// Записи истории выводов. Принимает: окружение, не раньше какого времени нужен вывод (мс; None — последние 7 дней).
/// Ошибки: связь, коды MEXC, ответ не массив.
pub(super) async fn list(ctx: &Ctx, since: Option<i64>) -> GatewayResult<Vec<Value>> {
    let spans = windows(since, chrono::Utc::now().timestamp_millis());
    if spans.is_empty() {
        return page(ctx, None).await;
    }
    let mut all = vec![];
    for span in spans {
        all.extend(page(ctx, Some(span)).await?);
    }
    Ok(all)
}

/// Записи около времени вывода: одно окно, один запрос — когда его время известно. Ошибки: как у list.
pub(super) async fn near(ctx: &Ctx, at: Option<i64>) -> GatewayResult<Vec<Value>> {
    let first = windows(at, chrono::Utc::now().timestamp_millis()).first().copied();
    page(ctx, first).await
}

async fn page(ctx: &Ctx, span: Option<(i64, i64)>) -> GatewayResult<Vec<Value>> {
    let mut p = vec![("limit", LIMIT.to_string())];
    if let Some((start, end)) = span {
        p.push(("startTime", start.to_string()));
        p.push(("endTime", end.to_string()));
    }
    let data = rest::signed(ctx, Method::GET, "/api/v3/capital/withdraw/history", p, Op::Other).await?;
    match data {
        Value::Array(rows) => Ok(rows),
        other => Err(errors::bad("withdraw/history не массив", &other.to_string())),
    }
}

/// ID вывода MEXC по своему withdrawOrderId. None — не найден или сбой.
pub(super) async fn find(ctx: &Ctx, order_id: &str, since: Option<i64>) -> Option<String> {
    let list = list(ctx, since).await.ok()?;
    list.iter()
        .find(|r| num::text_opt(r, "withdrawOrderId").as_deref() == Some(order_id))
        .and_then(|r| num::text_opt(r, "id"))
}

/// Вывод перевода ядра `req.deal_id` (шапка). Принимает: окружение, запрос (монета, сеть, сумма), не раньше какого времени.
/// Ошибки: связь; как у of_rows.
pub(super) async fn of_transfer(ctx: &Ctx, req: &WithdrawRequest, since: i64) -> GatewayResult<Option<Transfer>> {
    of_rows(ctx.venue(), &list(ctx, Some(since)).await?, req, since)
}

/// То же по прочитанным записям истории. Возвращает: принятый вывод с ID, хешем и комиссией; None — его там нет. Ошибки: подходит
/// несколько (NotApplicable); в записи нет ID, статуса или суммы (BadResponse).
pub fn of_rows(venue: VenueId, rows: &[Value], req: &WithdrawRequest, since: i64) -> GatewayResult<Option<Transfer>> {
    let many = |n| {
        let text = format!("по номеру {} в истории MEXC подходит выводов: {n} — выясняет человек", req.deal_id);
        GatewayError::new(ErrorCode::NotApplicable, Some(venue.clone()), text)
    };
    let Some(rec) = pick(rows, req).map_err(many)? else {
        return Ok(None);
    };
    let id = num::text(rec, "id")?;
    // Отклонённый — статусом вывода по этому ID (transfers.rs withdrawal_status).
    let status = withdraw_state(num::int(rec, "status")?).unwrap_or(TransferStatus::Pending);
    let mut t = transfer_of(venue, rec, &id, status)?;
    t.asset = req.asset.clone();
    t.network = req.network.clone();
    // Время вывода — чтобы статус по ID искался в том же окне (resolve.rs status_for).
    let applied = num::int(rec, "applyTime").unwrap_or(since);
    t.updated_at = chrono::DateTime::from_timestamp_millis(applied).unwrap_or(t.updated_at);
    Ok(Some(t))
}

/// Единственный подходящий вывод; отклонённые считаются, только если других нет. Принимает: записи, запрос. Ошибка: сколько
/// подходит, если больше одного.
pub(super) fn pick<'a>(rows: &'a [Value], req: &WithdrawRequest) -> Result<Option<&'a Value>, usize> {
    let own: Vec<&Value> = rows.iter().filter(|r| fits(r, req)).collect();
    let (dead, live): (Vec<&Value>, Vec<&Value>) =
        own.into_iter().partition(|r| matches!(num::int(r, "status"), Ok(8 | 9)));
    let found = if live.is_empty() { dead } else { live };
    if found.len() > 1 { Err(found.len()) } else { Ok(found.first().copied()) }
}

/// Тот же номер перевода, монета, сеть и сумма. Сумма записи — с комиссией или без неё. Ошибок нет.
fn fits(rec: &Value, req: &WithdrawRequest) -> bool {
    let text = |f: &str| num::text_opt(rec, f);
    let Some(own) = text("withdrawOrderId").and_then(|o| o.get(MARK..).map(str::to_owned)) else {
        return false;
    };
    let want: String =
        req.deal_id.chars().filter(char::is_ascii_alphanumeric).take(MAX_WITHDRAW_ORDER_ID - MARK).collect();
    let net = text("netWork").unwrap_or_default();
    let coin = text("coin").is_some_and(|c| {
        c == req.asset.ticker || c.eq_ignore_ascii_case(&format!("{}-{net}", req.asset.ticker))
    });
    let dec = |f: &str| num::dec_opt(rec, f).ok().flatten();
    let sum = dec("amount").is_some_and(|a| {
        a == req.amount || a + dec("transactionFee").unwrap_or(Decimal::ZERO) == req.amount
    });
    !want.is_empty() && own == want && coin && sum && (net.is_empty() || net == req.network)
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
