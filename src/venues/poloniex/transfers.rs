//! Файл: venues/poloniex/transfers.rs
//! Что делает: вывод с Poloniex по сети (withdrawalType 0) со своим withdrawOrderId (новым на каждую попытку) и его
//! статус; при неизвестном итоге — поиск вывода по withdrawOrderId в истории (сверка расчётного круга — withdraw_recover.rs).
//! Кто вызывает: mod.rs (функции контракта).
//! От чего зависит: rest.rs, activity.rs, num.rs, ctx.rs, errors.rs, order_rules.rs (свой id), core/types.
//! Настройки: venue.history_window_s [poloniex] (поиск и статус вывода — проверяется ДО отправки, урок 7).
//!
//! Официально (https://api-docs.poloniex.com/spot/api/private/wallet):
//! - Withdraw Currency V2 POST /v2/wallets/withdraw («10» на VIP0) — coin*, amount*, network («Required for on-chain
//!   withdrawal»; в SDK — обязательный: шлётся всегда), address, addressTag (memo — не шлётся: сети с memo не
//!   поддерживаются), allowBorrow (false), withdrawOrderId («up to 32 chars», «Duplicate values are treated as
//!   idempotent submissions»), withdrawalType «0» — on-chain. Ответ {withdrawalRequestsId}. «Immediately places a
//!   withdrawal … with no email confirmation». Входит ли комиссия в amount запроса — не описано (в истории amount —
//!   «including the fee»; проверить малым выводом, вопрос Тиграну).
//! - Статус — только списком GET /wallets/activity?activityType=withdrawals (activity.rs): запроса одного вывода по id
//!   нет. status — в документации «PROCESSING, AWAITING APPROVAL, COMPLETED, COMPLETE ERROR», в SDK — «PENDING,
//!   AWAITING APPROVAL, COMPLETE, COMPLETE ERROR»: принимаются оба написания (урок 2). AWAITING APPROVAL — ручная
//!   проверка биржей (вывод ждёт). Неизвестное значение — ошибка с сырым ответом, а не угадывание.

use chrono::Utc;
use reqwest::Method;
use serde_json::{Value, json};

use crate::core::types::{Transfer, TransferStatus, WithdrawRequest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;

use super::activity::{self, WITHDRAWALS};
use super::ctx::Ctx;
use super::errors::Op;
use super::{num, order_rules, rest};

/// Вывод. Принимает: запрос ядра (сеть — blockchain справочника). Возвращает: перевод Pending с withdrawalRequestsId.
/// Ошибки: окно поиска не задано, отказ Poloniex, «итог неизвестен» (и не найден).
pub async fn withdraw(ctx: &Ctx, req: WithdrawRequest) -> GatewayResult<Transfer> {
    if req.deal_id.is_empty() || req.amount <= rust_decimal::Decimal::ZERO {
        return Err(ctx.tag(GatewayError::new(
            ErrorCode::WithdrawRejected,
            None,
            format!(
                "Вывод не отправлен: пустой ID сделки или сумма {} не больше нуля",
                req.amount
            ),
        )));
    }
    // Урок 7: поиск вывода после отправки нужен окну — проверяется до денег.
    activity::window(ctx)?;
    let own_id = order_rules::client_id();
    let amount = req.amount.normalize().to_string();
    let body = json!({
        "coin": req.asset.ticker,
        "network": req.network,
        "amount": amount,
        "address": req.address,
        "allowBorrow": false,
        "withdrawOrderId": own_id,
        "withdrawalType": "0",
    });
    let sent = rest::signed(
        ctx,
        Method::POST,
        "/v2/wallets/withdraw",
        vec![],
        Some(body),
        Op::Withdraw,
    )
    .await;
    let sent = sent.and_then(|d| {
        num::text_opt(&d, "withdrawalRequestsId").ok_or_else(|| {
            let msg = format!("Вывод {own_id}: ответ без withdrawalRequestsId — итог неизвестен");
            ctx.tag(GatewayError::new(ErrorCode::OutcomeUnknown, None, msg))
                .with_raw(d.to_string())
        })
    });
    let venue_ref = match sent {
        Ok(id) => id,
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            let found = find(ctx, "withdrawOrderId", &own_id).await.ok().flatten();
            match found.and_then(|r| num::text_opt(&r, "withdrawalRequestsId")) {
                Some(id) => id,
                // Решение 619: ядро ищет дальше по своему withdrawOrderId (withdraw_recover.rs).
                None => return Err(e.pending(PendingRef::withdraw(&own_id))),
            }
        }
        Err(mut e) => {
            if e.code == ErrorCode::WithdrawRejected {
                e.message
                    .push_str(&withdraw_fields(&req.asset.ticker, &req.network, &amount));
            }
            return Err(e);
        }
    };
    Ok(Transfer {
        venue: ctx.venue(),
        asset: req.asset,
        network: req.network,
        amount: req.amount,
        status: TransferStatus::Pending,
        venue_ref,
        tx_hash: None,
        fee: None,
        updated_at: Utc::now(),
    })
}

/// Only public request fields; exclude the account, signature, destination address and client ID.
fn withdraw_fields(coin: &str, network: &str, amount: &str) -> String {
    format!("; отправлено в /v2/wallets/withdraw: coin={coin}, network={network}, amount={amount}")
}

/// Запись вывода по полю (withdrawalRequestsId / withdrawOrderId) в окне. Ok(None) — не найдена; сбой запроса —
/// ошибка (аудит круга Base 29.11.2026: сбой не читается как «не найден»).
/// Вызывают: withdraw (здесь) и withdraw_recover.rs (сверка вывода расчётного круга).
pub(super) async fn find(ctx: &Ctx, field: &str, value: &str) -> GatewayResult<Option<Value>> {
    Ok(activity::fetch(ctx, WITHDRAWALS)
        .await?
        .into_iter()
        .find(|r| num::text_opt(r, field).as_deref() == Some(value)))
}

/// status записи → статус ядра. «COMPLETE ERROR» документация не описывает: в записи есть txid — Sent, пришли ли монеты, скажет
/// получатель; хеш знает только бот (`sent`) — решает человек; хеша нет — отказ. Ошибки: WithdrawRejected — отказ; BadResponse —
/// прочее.
pub fn status(id: &str, rec: &Value, sent: bool) -> GatewayResult<TransferStatus> {
    match num::text(rec, "status")?.as_str() {
        "PROCESSING" | "PENDING" | "AWAITING APPROVAL" => Ok(TransferStatus::Pending),
        "COMPLETED" | "COMPLETE" => Ok(TransferStatus::Sent),
        "COMPLETE ERROR" if num::text_opt(rec, "txid").is_some() => Ok(TransferStatus::Sent),
        "COMPLETE ERROR" if sent => {
            let what = format!("вывод {id} — COMPLETE ERROR, а хеш у него был: деньги могли уйти, проверьте на Poloniex");
            Err(super::errors::bad(&what, &rec.to_string()))
        }
        "COMPLETE ERROR" => {
            let text = format!("Poloniex: вывод {id} — COMPLETE ERROR");
            Err(GatewayError::new(ErrorCode::WithdrawRejected, None, text).with_raw(rec.to_string()))
        }
        other => Err(super::errors::bad(&format!("неизвестный статус вывода {other}"), &rec.to_string())),
    }
}

/// Статус вывода по withdrawalRequestsId (status). Принимает: окружение, ID, знает ли бот уже хеш. Ошибки: не найден, отказ,
/// неизвестный статус, окно не задано, связь.
pub async fn withdrawal_status(ctx: &Ctx, id: &str, sent: bool) -> GatewayResult<Transfer> {
    let list = activity::fetch(ctx, WITHDRAWALS).await?;
    let rec = list
        .iter()
        .find(|r| num::text_opt(r, "withdrawalRequestsId").as_deref() == Some(id))
        .ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                format!("Poloniex: вывод {id} не найден в истории (окно venue.history_window_s)"),
            ))
        })?;
    let status = status(id, rec, sent).map_err(|e| ctx.tag(e))?;
    let ticker = num::text(rec, "currency")?.to_ascii_uppercase();
    activity::transfer(ctx, rec, &ticker, "", id, status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn withdrawal_refusal_shows_only_the_public_wire_fields() {
        assert_eq!(
            withdraw_fields("山野万里", "BSC", "2365410.86"),
            "; отправлено в /v2/wallets/withdraw: coin=山野万里, network=BSC, amount=2365410.86"
        );
    }
}
