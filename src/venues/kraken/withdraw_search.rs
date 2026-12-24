//! Файл: venues/kraken/withdraw_search.rs
//! Что делает: решение 619 — поиск своего вывода Kraken с неизвестным итогом среди последних: своего ID у вывода нет, поэтому
//! сверяются метод, address_id книги, монета, сумма и время создания. Выбор «ровно одна свободная запись» —
//! gateway/own_op.rs one.
//! Кто вызывает: transfers.rs (сразу после сбоя), resolve.rs (позднее выяснение ядром).
//! От чего зависит: transfers.rs (recent), num.rs, ctx.rs, gateway/own_op.rs. Настройки: venue.funding_list_limit — значением.
//!
//! Официально: GET /funding/v1/withdrawals https://docs.kraken.com/api-reference/funding-beta/list-funding-withdrawals.md —
//! «from newest to oldest»; withdrawal_id, amount {asset, amount}, fee {asset, amount}, method_id, create_time, address_id.
//! Записанного ответа нет — проверено по документации.

use chrono::DateTime;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::gateway::errors::GatewayResult;
use crate::gateway::own_op::{self, WITHDRAW_SLACK_MS};

use super::ctx::Ctx;
use super::num;
use super::transfers::recent;

/// Чем найти вывод Kraken (PendingRef.parse, решение 619): своего ID у вывода нет — метод, адрес книги, монета, сумма.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sent {
    pub method_id: String,
    pub address_id: String,
    pub coin: String,
    /// Отправленная сумма (после округления, комиссия внутри).
    pub amount: Decimal,
}

/// Что делает: withdrawal_id выводов с теми же реквизитами, созданных не раньше отправки (same_rows). Принимает: окружение,
/// venue.funding_list_limit (решение 398 — прочитан до вывода), реквизиты, время отправки (Unix, с). Ошибки: запрос.
pub async fn matches(ctx: &Ctx, limit: u64, x: &Sent, sent_s: i64) -> GatewayResult<Vec<String>> {
    Ok(same_rows(&recent(ctx, limit).await?, x, sent_s))
}

/// Что делает: записи того же метода, адреса и монеты с той же суммой, созданные не раньше отправки (допуск часов
/// WITHDRAW_SLACK_MS; прежний такой же вывод бота отсеивает own_op::one). amount — «Withdrawal amount», до или после комиссии —
/// документация не говорит: годится и amount, и amount + fee той же монеты. Возвращает: withdrawal_id. Ошибок нет.
pub fn same_rows(rows: &[Value], x: &Sent, sent_s: i64) -> Vec<String> {
    let is = |r: &Value, f: &str, want: &str| num::text_opt(r, f).as_deref() == Some(want);
    let sum = |r: &Value, f: &str| r.get(f).and_then(|v| num::amount_of(v).ok()).filter(|(c, _)| *c == x.coin).map(|(_, a)| a);
    let at = |r: &Value| num::text_opt(r, "create_time").and_then(|t| DateTime::parse_from_rfc3339(&t).ok());
    rows.iter()
        .filter(|r| is(r, "method_id", &x.method_id) && is(r, "address_id", &x.address_id))
        .filter(|r| sum(r, "amount").is_some_and(|a| a == x.amount || a + sum(r, "fee").unwrap_or_default() == x.amount))
        .filter(|r| own_op::since(Some(sent_s), at(r).map(|t| t.timestamp_millis()), WITHDRAW_SLACK_MS))
        .filter_map(|r| num::text_opt(r, "withdrawal_id"))
        .collect()
}
