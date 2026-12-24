//! Файл: venues/kraken/transfers.rs
//! Что делает: вывод с Kraken в сеть (Funding (Beta): метод монеты на сети BSC, address_id из адресной книги, комиссия
//! внутри суммы по котировке, сверка адреса expected_address) и его статус; поиск вывода при неизвестном итоге (своего
//! id у вывода Kraken нет: withdraw_search.rs, ровно одна свободная запись — решение 619; дальше ищет resolve.rs). Ядро считает «уйдёт сумма, дойдёт сумма минус комиссия» (core/credit_expect.rs) — это
//! fee_included = true: gross = сумма ядра, net = сумма − комиссия. Комиссия котировки больше комиссии справочника
//! (её учло ядро) — вывод не отправляется.
//! Кто вызывает: mod.rs (функции контракта).
//! От чего зависит: rest.rs, num.rs, wallet.rs, withdraw_addr.rs, withdraw_search.rs, methods.rs, ctx.rs, errors.rs.
//! Настройки: venue.funding_list_limit [kraken] — у вывода читается до отправки и передаётся значением (решение 398).
//!
//! Официально (OpenAPI spot-rest.yaml, https://docs.kraken.com/api-reference/funding-beta/create-funding-withdrawal.md):
//! POST /funding/v1/withdrawals — scope {method_id}, address_id, amount {asset_amount {asset {class, name}, amount}},
//! fee {quoted_fee {token} | current_fee {max_fee}, fee_included}, expected_address («Must match the address stored
//! for address_id»); ответ withdrawal_id, net_amount, gross_amount, fee, approval_request_id («the withdrawal is parked
//! until the request is granted and cancelled if it is not» — кто одобряет, не описано: в журнал). Право «Funds
//! permissions - Withdraw». GET /funding/v1/withdrawals — фильтра по id нет: последние venue.funding_list_limit;
//! status pending, success, failed; onchain_transaction, method_id, address_id, create_time.

use chrono::Utc;
use reqwest::Method;
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::{Value, json};

use crate::core::types::{Asset, Cost, CostKind, Transfer, TransferStatus, WithdrawRequest};
use crate::gateway::{errors::{ErrorCode, GatewayError, GatewayResult}, unsent::BeforeSend};
use crate::gateway::own_op;
use crate::gateway::pending::PendingRef;
use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::deposits::tx_of;
use super::errors::{Op, bad};
use super::methods::{CLASS, Dir};
use super::withdraw_search::{Sent, matches};
use super::{num, rest, wallet, withdraw_addr};

const PATH: &str = "/funding/v1/withdrawals";

/// Вывод. Принимает: запрос ядра (сеть — сеть ядра). Возвращает: перевод Pending с withdrawal_id.
/// Ошибки: адреса нет в книге, комиссия выросла, сумма меньше минимума, отказ Kraken, «итог неизвестен» (и не найден).
pub async fn withdraw(ctx: &Ctx, req: WithdrawRequest) -> GatewayResult<Transfer> {
    let reject = |m: String| ctx.tag(GatewayError::new(ErrorCode::WithdrawRejected, None, m));
    let (method_id, info) =
        wallet::method(ctx, &req.asset.ticker, &req.network, Dir::Withdraw).await.before_send()?;
    let mut amount = req.amount;
    if let Some(dp) = info.withdraw_precision {
        amount = amount.round_dp_with_strategy(dp, RoundingStrategy::ToZero);
    }
    if amount <= Decimal::ZERO || info.withdraw_min.is_some_and(|m| amount < m) {
        return Err(reject(format!(
            "Вывод не отправлен: сумма {amount} {} меньше минимума метода {:?}",
            req.asset.ticker, info.withdraw_min
        )));
    }
    let (address_id, stored) = withdraw_addr::address_id(ctx, &method_id, &req.address).await.before_send()?;
    let q = withdraw_addr::quote(ctx, &method_id, amount).await.before_send()?;
    let known = info.withdraw_fee.unwrap_or(Decimal::ZERO);
    if info.withdraw_fee.is_none() || q.fee > known || q.net <= Decimal::ZERO {
        return Err(reject(format!(
            "Вывод не отправлен: комиссия Kraken на сумму {amount} — {} (справочник: {:?}), дойдёт {}",
            q.fee, info.withdraw_fee, q.net
        )));
    }
    let asset = json!({"class": CLASS, "name": req.asset.ticker});
    let fee = match &q.token {
        Some(t) => json!({"quoted_fee": {"token": t}, "fee_included": true}),
        None => {
            json!({"current_fee": {"max_fee": {"asset_amount": {"asset": asset, "amount": q.fee.normalize().to_string()}}}, "fee_included": true})
        }
    };
    let body = json!({
        "scope": {"method_id": method_id},
        "address_id": address_id,
        "amount": {"asset_amount": {"asset": asset, "amount": amount.normalize().to_string()}},
        "fee": fee,
        "expected_address": stored,
    });
    // Решение 398: поиск вывода с неизвестным итогом (withdraw_search.rs) — по venue.funding_list_limit, прочитанному до денег: не
    // задана — вывода нет (раньше: вывод ушёл, а поиск молча не работал — «итог неизвестен»).
    let limit = ctx.int("venue.funding_list_limit")?;
    let (sent_ms, coin) = (Utc::now().timestamp_millis(), req.asset.ticker.clone());
    let (key, sent_s) = (own_op::label(sent_ms, &req.deal_id), sent_ms.div_euclid(1000));
    let (x, terms) = (Sent { method_id, address_id, coin, amount }, own_op::terms(&req, amount));
    own_op::begin(&ctx.venue(), &key, &terms);
    let sent = rest::funding(ctx, Method::POST, PATH, vec![], Some(body), Op::Withdraw).await;
    let sent = sent.and_then(|v| match num::text_opt(&v, "withdrawal_id") {
        Some(id) => Ok((id, v)),
        None => {
            let m = "Вывод Kraken: ответ без withdrawal_id — итог неизвестен";
            Err(ctx.tag(GatewayError::new(ErrorCode::OutcomeUnknown, None, m)).with_raw(v.to_string()))
        }
    });
    let venue_ref = match sent {
        Ok((id, v)) => {
            if let Some(a) = num::text_opt(&v, "approval_request_id") {
                let m = format!("Вывод {id} ждёт одобрения Kraken (approval_request_id {a}) — без одобрения отменится");
                ctx.log(Level::Warn, "venue.transfer", m).await;
            }
            id
        }
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            let ids = matches(ctx, limit, &x, sent_s).await.unwrap_or_default();
            match own_op::one(&ctx.venue(), &key, &terms, ids).ok().flatten() {
                Some(id) => id,
                // Решение 619: ядро ищет дальше теми же реквизитами (resolve.rs).
                None => {
                    let parse = serde_json::to_value(&x).ok();
                    return Err(e.pending(PendingRef { sent_at_s: Some(sent_s), parse, ..PendingRef::withdraw(&key) }));
                }
            }
        }
        Err(e) => {
            own_op::refused(&ctx.venue(), &key);
            return Err(e);
        }
    };
    if let Some(m) = own_op::claim(&ctx.venue(), &venue_ref, &key) {
        ctx.log(Level::Error, "venue.transfer", m).await;
    }
    Ok(Transfer {
        venue: ctx.venue(),
        asset: req.asset,
        network: req.network,
        amount,
        status: TransferStatus::Pending,
        venue_ref,
        tx_hash: None,
        fee: Some(Cost::new(
            CostKind::WithdrawFee,
            q.fee,
            info.asset.ticker,
            false,
        )),
        updated_at: Utc::now(),
    })
}

/// Последние выводы. Принимает: окружение, сколько (venue.funding_list_limit — читает вызывающий). Ошибки: связь, Kraken.
pub(super) async fn recent(ctx: &Ctx, limit: u64) -> GatewayResult<Vec<Value>> {
    let q = vec![rest::p("limit", limit.to_string())];
    let v = rest::funding(ctx, Method::GET, PATH, q, None, Op::Other).await?;
    Ok(v.get("withdrawals")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default())
}

/// Статус вывода по withdrawal_id. Ошибки: не найден в последних, failed (WithdrawRejected), связь.
pub async fn withdrawal_status(ctx: &Ctx, id: &str) -> GatewayResult<Transfer> {
    let rows = recent(ctx, ctx.int("venue.funding_list_limit")?).await?;
    let rec = rows
        .iter()
        .find(|r| num::text_opt(r, "withdrawal_id").as_deref() == Some(id))
        .ok_or_else(|| {
            let m = format!("Kraken: вывода {id} нет среди последних (venue.funding_list_limit)");
            ctx.tag(GatewayError::new(ErrorCode::BadResponse, None, m))
        })?;
    let status = status(id, rec).map_err(|e| ctx.tag(e))?;
    let (ticker, amount) = num::amount_of(rec.get("amount").unwrap_or(&Value::Null))?;
    let fee = rec
        .get("fee")
        .map(num::amount_of)
        .transpose()?
        .map(|(t, f)| Cost::new(CostKind::WithdrawFee, f, t, false));
    Ok(Transfer {
        venue: ctx.venue(),
        asset: Asset {
            chain: None,
            ticker,
            contract: None,
        },
        network: num::text_opt(rec, "method_id").unwrap_or_default(),
        amount,
        status,
        venue_ref: id.to_string(),
        tx_hash: tx_of(rec, None),
        fee,
        updated_at: Utc::now(),
    })
}

/// status записи → статус ядра; перечень документации (List Funding Withdrawals, 24.12.2026) — pending, success, failed.
/// Ошибки: WithdrawRejected — только failed; BadResponse — иное слово.
pub fn status(id: &str, rec: &Value) -> GatewayResult<TransferStatus> {
    let m = || format!("Kraken: вывод {id} — failed");
    match num::text(rec, "status")?.as_str() {
        "success" => Ok(TransferStatus::Sent),
        "pending" if tx_of(rec, None).is_some() => Ok(TransferStatus::Sent),
        "pending" => Ok(TransferStatus::Pending),
        "failed" => Err(GatewayError::new(ErrorCode::WithdrawRejected, None, m()).with_raw(rec.to_string())),
        other => Err(bad(&format!("неизвестный статус вывода {other}"), &rec.to_string())),
    }
}
