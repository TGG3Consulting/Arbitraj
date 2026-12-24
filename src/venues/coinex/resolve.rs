//! Файл: venues/coinex/resolve.rs
//! Что делает: решение 619 — создан ли вывод CoinEx с неизвестным исходом: запись истории выводов со своей меткой remark
//! (новая у каждой попытки), и только если у неё те же монета, сеть, адрес и сумма, а создана она не раньше отправки.
//! Метка своя, а реквизиты чужие — сразу человек. Не найдена на последней странице — «пока не найден», это не «не ушёл».
//! Ордер по своему ID у CoinEx не найти (README.md) — исход ордера проверяет человек.
//! Кто вызывает: mod.rs (Venue::resolve_withdraw) — ядро core/outcome_resolve.rs.
//! От чего зависит: transfers.rs (look), num.rs, ctx.rs, gateway/{own_op, pending}.rs.
//! Настройки: venue.history_page_limit [coinex].
//!
//! Официально: Get Withdrawal History GET /assets/withdraw
//! https://docs.coinex.com/api/v2/assets/deposit-withdrawal/http/list-withdrawal-history — withdraw_id, created_at, ccy,
//! chain, amount, actual_amount, tx_fee, to_address, remark; поиска по remark нет. Входит ли комиссия в amount записи —
//! не сказано: годится и amount, и amount − tx_fee. Записанного ответа нет — проверено по документации.

use rust_decimal::Decimal;
use serde_json::Value;

use crate::core::types::{Transfer, WithdrawRequest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::own_op::{self, CLOCK_SLACK_MS};
use crate::gateway::pending::{self, PendingRef};

use super::ctx::Ctx;
use super::{num, transfers};

/// Что делает: создан ли вывод (шапка). Принимает: окружение, исходный запрос, «чем найти» (remark, время отправки).
/// Возвращает: Some(перевод Pending с withdraw_id); None — записи пока нет. Ошибки: запрос; NotApplicable — метки или
/// времени отправки нет, реквизиты записи не те (исход проверяет человек).
pub async fn withdraw(ctx: &Ctx, req: WithdrawRequest, p: &PendingRef) -> GatewayResult<Option<Transfer>> {
    let (Some(remark), Some(sent)) = (p.client_id.as_deref(), p.sent_at_s) else {
        let m = "вывод CoinEx без своей метки и времени отправки не найти";
        return Err(ctx.tag(GatewayError::new(ErrorCode::NotApplicable, None, m)));
    };
    let limit = ctx.int("venue.history_page_limit")?;
    let Some(rec) = transfers::look(ctx, &req.asset.ticker, remark, limit).await? else {
        return Ok(None);
    };
    if let Some(why) = alien(&rec, &req, sent) {
        return Err(own_op::stranger(&ctx.venue(), &format!("remark {remark}: {why}")));
    }
    Ok(num::text_opt(&rec, "withdraw_id").map(|id| pending::created(ctx.venue(), req, id)))
}

/// Что делает: чем запись не похожа на наш вывод. Принимает: запись истории, исходный запрос, время отправки (Unix, с).
/// Возвращает: None — реквизиты те же; Some — что не совпало. Ошибок нет.
pub fn alien(rec: &Value, req: &WithdrawRequest, sent_s: i64) -> Option<String> {
    let is = |f: &str, want: &str| num::text_opt(rec, f).is_some_and(|v| v.eq_ignore_ascii_case(want));
    let sum = |f: &str| num::dec_opt(rec, f).ok().flatten();
    let at = rec.get("created_at").and_then(Value::as_i64);
    if !is("ccy", &req.asset.ticker) || !is("chain", &req.network) {
        Some("другая монета или сеть".into())
    } else if !is("to_address", &req.address) {
        Some("другой адрес".into())
    } else if !sum("amount").is_some_and(|a| a == req.amount || a - sum("tx_fee").unwrap_or(Decimal::ZERO) == req.amount) {
        Some(format!("сумма {:?}, отправлено {}", sum("amount"), req.amount))
    } else if !own_op::since(Some(sent_s), at, CLOCK_SLACK_MS) {
        Some(format!("создан в {at:?} мс, отправлен в {sent_s} с"))
    } else {
        None
    }
}
