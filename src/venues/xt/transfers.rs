//! Файл: venues/xt/transfers.rs
//! Что делает: вывод с XT.com по сети и его статус; поиск вывода по своему clientOrderId при неизвестном итоге. Оба
//! запроса — не чаще одного в секунду на ключ (общая очередь адаптера).
//! Кто вызывает: mod.rs (функции контракта).
//! От чего зависит: rest.rs, num.rs, order_rules.rs (число JSON), ctx.rs, errors.rs, core/types.
//! Настройки: нет своих.
//!
//! Официально:
//! - POST /v4/withdraw (https://doc.xt.com/docs/spot/Deposit&Withdrawal/Withdraw, `_deposit_withdrawal/withdraw.md`, «1/s/apikey»):
//!   тело JSON currency, chain, amount («Withdrawal amount, including handling fee» — как считает ядро: приход = сумма −
//!   комиссия), address, memo, clientOrderId «^[a-zA-Z0-9_]{4,32}$»; ответ result {id}.
//! - GET /v4/withdraw?recordId=|clientOrderId= (https://doc.xt.com/docs/spot/Deposit&Withdrawal/WithdrawDetail, «1/s/apikey»): id, clientOrderId,
//!   currency, chain, address, status, amount, fee, transactionId, confirmations. Статусы — publicModule.md: SUBMIT,
//!   REVIEW (ручная проверка), AUDITED, AUDITED_AGAIN, PENDING («already on-chaining»), SUCCESS, FAIL, CANCEL.
//! - Адресная книга: коды WITHDRAW_004 «The withdrawal address is not added», WITHDRAW_016 — адрес кошелька DEX, видимо,
//!   надо добавить в кабинете заранее (в документации не описано — вопрос Тиграну). Поле type ответа в документации —
//!   CHAIN_TRANSFER/INTERNAL_TRANSFER, в примере — число 0: не читается.

use std::sync::LazyLock;
use std::time::Duration;

use chrono::Utc;
use reqwest::Method;
use serde_json::{Value, json};
use tokio::sync::Mutex;
use tokio::time::Instant;

use crate::core::types::{Asset, Cost, CostKind, Transfer, TransferStatus, WithdrawRequest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;

use super::ctx::{Ctx, currency, ticker};
use super::errors::{self, Op};
use super::order_rules::number;
use super::{num, rest};

/// Длина clientOrderId — из документации: «^[a-zA-Z0-9_]{4,32}$».
const MAX_CLIENT_ID: usize = 32;
/// Пауза между запросами /v4/withdraw — из документации («1/s/apikey»).
const WITHDRAW_GAP: Duration = Duration::from_millis(1000);
/// Когда /v4/withdraw (вывод или статус) запрошен последний раз (один адаптер XT на процесс).
static LAST: LazyLock<Mutex<Option<Instant>>> = LazyLock::new(|| Mutex::new(None));

/// Ждёт очереди /v4/withdraw (1 запрос в секунду). Ошибок нет.
/// Решение 516: признак «запрос начат» (gateway/request_start.rs); замок отпускается до HTTP, как раньше.
async fn turn() {
    drop(crate::gateway::request_start::turn(&LAST, WITHDRAW_GAP).await);
}

/// Вывод. Принимает: запрос ядра (сеть — chain). Возвращает: перевод Pending с id XT.
/// Ошибки: ключи, отказ XT (WithdrawRejected; InvalidAddress — WITHDRAW_004 «адрес не добавлен»; AccountRestricted —
/// аккаунт, errors.rs), OutcomeUnknown — ответа нет и вывод не найден по clientOrderId.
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
    // Свой id — новый на каждую попытку (метка попытки в начале, решение 114).
    let attempt = Utc::now().timestamp_millis().rem_euclid(1_000_000_000);
    let client_id: String = format!("w{attempt:09}_{}", req.deal_id)
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .take(MAX_CLIENT_ID)
        .collect();
    let body = json!({
        "currency": currency(&req.asset.ticker),
        "chain": req.network,
        "amount": number(req.amount),
        "address": req.address,
        "clientOrderId": client_id,
    });
    turn().await;
    if crate::gateway::settlement_intent::active() {
        crate::gateway::settlement_intent::before_send(
            &crate::gateway::pending::PendingRef::withdraw(&client_id),
        )
        .await?;
    }
    let sent = rest::signed(
        ctx,
        Method::POST,
        "/v4/withdraw",
        vec![],
        Some(body),
        Op::Withdraw,
    )
    .await;
    let sent = sent.and_then(|d| {
        num::text_opt(&d, "id").ok_or_else(|| {
            let msg = format!("Вывод {client_id}: ответ без id — итог неизвестен");
            ctx.tag(GatewayError::new(ErrorCode::OutcomeUnknown, None, msg))
                .with_raw(d.to_string())
        })
    });
    let venue_ref = match sent {
        Ok(id) => id,
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            // Решение 231: «чем найти» — свой clientOrderId (ядро поищет ещё, outcome_resolve.rs).
            let e = e.pending(PendingRef::withdraw(&client_id));
            // Найден — итог по его status: FAIL / CANCEL — отказ (вывод не выполнен), не «принят» (аудит круга Base).
            match detail_opt(ctx, ("clientOrderId", client_id.clone())).await {
                Ok(Some(r)) => match num::text_opt(&r, "id") {
                    Some(id) => match status_of(ctx, &id, &r) {
                        Err(x) if x.code == ErrorCode::WithdrawRejected => return Err(x),
                        Err(_) => return Err(e),
                        Ok(_) => id,
                    },
                    None => return Err(e),
                },
                _ => return Err(e),
            }
        }
        Err(e) => return Err(e),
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

/// Запись вывода по recordId или clientOrderId (в очереди 1/с). Ok(None) — записи нет (пусто или без id). Ошибки:
/// связь, коды XT — сбой остаётся сбоем.
pub(super) async fn detail_opt(
    ctx: &Ctx,
    by: (&'static str, String),
) -> GatewayResult<Option<Value>> {
    turn().await;
    let rec = rest::signed(ctx, Method::GET, "/v4/withdraw", vec![by], None, Op::Other).await?;
    Ok((!rec.is_null() && num::text_opt(&rec, "id").is_some()).then_some(rec))
}

/// Запись вывода по recordId или clientOrderId. Ошибки: связь, коды XT, пусто — не найден (BadResponse).
pub(super) async fn detail(ctx: &Ctx, by: (&'static str, String)) -> GatewayResult<Value> {
    let what = format!("{}={}", by.0, by.1);
    detail_opt(ctx, by).await?.ok_or_else(|| {
        ctx.tag(GatewayError::new(
            ErrorCode::BadResponse,
            None,
            format!("Вывод {what} не найден на XT"),
        ))
    })
}

/// Статус вывода по id XT. SUBMIT, REVIEW, AUDITED, AUDITED_AGAIN → Pending; PENDING → Sent (если есть хеш) или
/// Pending; SUCCESS → Sent; FAIL, CANCEL → отказ. Ошибки: не найден, связь, неописанный статус.
pub async fn withdrawal_status(ctx: &Ctx, id: &str) -> GatewayResult<Transfer> {
    let rec = detail(ctx, ("recordId", id.to_string())).await?;
    let status = status_of(ctx, id, &rec)?;
    transfer(ctx, &rec, id, status)
}

/// Что делает: статус записи вывода (publicModule.md, перечень в шапке) → статус ядра. Принимает: id, запись.
/// Возвращает: Pending / Sent. Ошибки: WithdrawRejected — FAIL / CANCEL (вывод не выполнен, с записью); BadResponse —
/// статус вне перечня документации или нет поля.
pub(super) fn status_of(ctx: &Ctx, id: &str, rec: &Value) -> GatewayResult<TransferStatus> {
    let st = num::text(rec, "status")?;
    let has_hash = num::text_opt(rec, "transactionId").is_some();
    let status = match st.as_str() {
        "SUBMIT" | "REVIEW" | "AUDITED" | "AUDITED_AGAIN" => TransferStatus::Pending,
        "PENDING" if has_hash => TransferStatus::Sent,
        "PENDING" => TransferStatus::Pending,
        "SUCCESS" => TransferStatus::Sent,
        "FAIL" | "CANCEL" => {
            return Err(ctx.tag(
                GatewayError::new(
                    ErrorCode::WithdrawRejected,
                    None,
                    format!("XT: вывод {id} не выполнен (status {st})"),
                )
                .with_raw(rec.to_string()),
            ));
        }
        other => {
            return Err(errors::bad(
                &format!("статус вывода {other} не описан в документации XT — проверить вручную"),
                &rec.to_string(),
            ));
        }
    };
    Ok(status)
}

/// Перевод формата ядра из записи вывода или депозита. Ошибки: нет currency/amount.
pub(super) fn transfer(
    ctx: &Ctx,
    rec: &Value,
    venue_ref: &str,
    status: TransferStatus,
) -> GatewayResult<Transfer> {
    let t = ticker(&num::text(rec, "currency")?);
    let fee =
        num::dec_opt(rec, "fee")?.map(|f| Cost::new(CostKind::WithdrawFee, f, t.clone(), false));
    Ok(Transfer {
        venue: ctx.venue(),
        asset: Asset {
            chain: None,
            ticker: t,
            contract: None,
        },
        network: num::text_opt(rec, "chain").unwrap_or_default(),
        amount: num::dec(rec, "amount")?,
        status,
        venue_ref: venue_ref.to_string(),
        tx_hash: num::text_opt(rec, "transactionId"),
        fee,
        updated_at: Utc::now(),
    })
}
