//! Файл: venues/mexc/transfers.rs
//! Что делает: вывод с MEXC (новый эндпоинт) и его статус; поиск вывода по своему withdrawOrderId при неизвестном
//! итоге (решение 118, А-🟠5). Статус депозита — deposits.rs. Расчётный круг USDC Base: в его шаге свой
//! withdrawOrderId сохраняется до POST (settlement_intent::before_send), сверка — resolve.rs по истории выводов.
//! Кто вызывает: mod.rs (функции контракта), deposits.rs (hash, transfer).
//! От чего зависит: rest.rs, num.rs, ctx.rs, errors.rs, core/types.
//! Настройки: нет своих.
//!
//! Официальная документация:
//! - POST /api/v3/capital/withdraw (SPOT_WITHDRAW_WRITE, вес 1) https://www.mexc.com/api-docs/spot-v3/wallet-endpoints/withdrawnew
//!   — coin*, withdrawOrderId, netWork («Can get netWork via … config/getall … networkList»), address*, amount*;
//!   ответ {"id"}. Старый withdraw/apply — «offline soon», не используется.
//! - GET /api/v3/capital/withdraw/history (вес 1) …/withdraw-history-supporting-network — status: 1 APPLY,
//!   2 AUDITING, 3 WAIT, 4 PROCESSING, 5 WAIT_PACKAGING, 6 WAIT_CONFIRM, 7 SUCCESS, 8 FAILED, 9 CANCEL, 10 MANUAL;
//!   txId и transHash (в примере txId: null, transHash заполнен — берём любой непустой), transactionFee.
//! - Ответ withdraw/history содержит withdrawOrderId — по нему ищется вывод, если ответ на вывод не получен.

use chrono::Utc;
use reqwest::Method;
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::core::types::{Asset, Cost, CostKind, Transfer, TransferStatus, WithdrawRequest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;
use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::errors::{self, Op};
use super::{num, rest};

/// Длина withdrawOrderId — документация предела не задаёт; берём как у BingX (буквы и цифры, до 32).
const MAX_WITHDRAW_ORDER_ID: usize = 32;
/// Сколько записей истории выводов просить: limit — «default 1000, max 1000» (документация withdraw/history).
const HISTORY_LIMIT: &str = "1000";

/// Вывод (новый эндпоинт). Принимает: запрос ядра (сеть — код netWork). Возвращает: перевод Pending с ID MEXC.
/// Ошибки: ключи, отказ MEXC (WithdrawRejected; InvalidAddress — 10212 адрес не в списке или недействителен;
/// AccountRestricted — аккаунт, errors.rs),
/// «итог неизвестен» (нет ответа или ответ без id, и вывод не найден в истории по withdrawOrderId).
pub async fn withdraw(ctx: &Ctx, req: WithdrawRequest) -> GatewayResult<Transfer> {
    // Решение 118, А-🟠5 (как решение 114 у ордеров): метка попытки — миллисекунды (9 цифр) в начале, чтобы обрезка
    // по длине её не съела; номер сделки — для поиска. Правил уникальности withdrawOrderId в документации нет.
    let attempt = Utc::now().timestamp_millis().rem_euclid(1_000_000_000);
    let order_id: String = format!("w{attempt:09}{}", req.deal_id)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(MAX_WITHDRAW_ORDER_ID)
        .collect();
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
    let amount = req.amount.normalize().to_string();
    let params = vec![
        ("coin", req.asset.ticker.clone()),
        ("withdrawOrderId", order_id.clone()),
        ("netWork", req.network.clone()),
        ("address", req.address.clone()),
        ("amount", amount.clone()),
    ];
    // Расчётный круг USDC Base: свой withdrawOrderId сохраняется ядром ДО отправки (вне круга — ничего не делает).
    if crate::gateway::settlement_intent::active() {
        crate::gateway::settlement_intent::before_send(&PendingRef::withdraw(&order_id)).await?;
    }
    let sent = rest::signed(
        ctx,
        Method::POST,
        "/api/v3/capital/withdraw",
        params,
        Op::Withdraw,
    )
    .await;
    // А-🟠3: HTTP успешен, а id нет — итог неизвестен (повтор дал бы второй вывод).
    let sent = sent.and_then(|d| {
        num::text_opt(&d, "id").ok_or_else(|| {
            let msg = format!("Вывод {order_id}: ответ без id — итог неизвестен");
            ctx.tag(GatewayError::new(ErrorCode::OutcomeUnknown, None, msg))
                .with_raw(d.to_string())
        })
    });
    // Результат первичной заявки, до сверки истории при неизвестном исходе.
    // Кошелёк DEX записан в карточке сделки. Сравниваем точную строку address из этой заявки.
    let fingerprint = hex::encode(Sha256::digest(req.address.as_bytes()));
    let outcome = match &sent {
        Ok(_) => "получен ID вывода".to_owned(),
        Err(e) => format!("{:?}", e.code),
    };
    let note = format!(
        "{}: заявка вывода {} {}, netWork={}, withdrawOrderId={}, SHA-256 адреса={fingerprint}; результат адаптера: {outcome}",
        req.deal_id, amount, req.asset.ticker, req.network, order_id
    );
    let _ = ctx
        .journal
        .write(
            Level::Info,
            "mexc.withdraw_attempt",
            Some(super::ctx::ID),
            note,
            None,
        )
        .await;
    let venue_ref = match sent {
        Ok(id) => id,
        // А-🟠5: итог неизвестен — поиск в истории по своему withdrawOrderId.
        Err(e) if e.code == ErrorCode::OutcomeUnknown => match find(ctx, &order_id).await {
            Some(id) => id,
            // Решение 231: «чем найти» — свой withdrawOrderId (ядро поищет ещё, outcome_resolve.rs).
            None => return Err(e.pending(PendingRef::withdraw(&order_id))),
        },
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

/// История выводов (последние 7 дней по умолчанию документации). Ошибки: связь, коды MEXC, ответ не массив.
async fn history(ctx: &Ctx) -> GatewayResult<Vec<Value>> {
    let p = vec![("limit", HISTORY_LIMIT.to_string())];
    let data = rest::signed(
        ctx,
        Method::GET,
        "/api/v3/capital/withdraw/history",
        p,
        Op::Other,
    )
    .await?;
    data.as_array()
        .cloned()
        .ok_or_else(|| errors::bad("withdraw/history не массив", &data.to_string()))
}

/// ID вывода MEXC по своему withdrawOrderId (поле есть в ответе withdraw/history). None — не найден или сбой.
pub(super) async fn find(ctx: &Ctx, order_id: &str) -> Option<String> {
    let list = history(ctx).await.ok()?;
    list.iter()
        .find(|r| num::text_opt(r, "withdrawOrderId").as_deref() == Some(order_id))
        .and_then(|r| num::text_opt(r, "id"))
}

/// Статус вывода по ID MEXC. 1–6, 10 → Pending (ждём); 7 → Sent (есть хеш); 8, 9 → отказ с причиной.
/// Ошибки: вывод не найден, неизвестный статус, связь.
pub async fn withdrawal_status(ctx: &Ctx, id: &str) -> GatewayResult<Transfer> {
    let list = history(ctx).await?;
    let rec = list
        .iter()
        .find(|r| num::text_opt(r, "id").as_deref() == Some(id));
    let rec = rec.ok_or_else(|| {
        ctx.tag(GatewayError::new(
            ErrorCode::BadResponse,
            None,
            format!("Вывод {id} не найден в истории MEXC"),
        ))
    })?;
    let status = match withdraw_state(num::int(rec, "status")?) {
        Ok(st) => st,
        Err(s @ (8 | 9)) => {
            let why = if s == 8 { "FAILED" } else { "CANCEL" };
            let remark = num::text_opt(rec, "remark").unwrap_or_default();
            return Err(ctx.tag(
                GatewayError::new(
                    ErrorCode::WithdrawRejected,
                    None,
                    format!("MEXC: вывод {id} — {why} {remark}"),
                )
                .with_raw(rec.to_string()),
            ));
        }
        Err(other) => {
            return Err(errors::bad(
                &format!("неизвестный статус вывода {other}"),
                &rec.to_string(),
            ));
        }
    };
    transfer(ctx, rec, id, status)
}

/// Что делает: статус записи истории вывода (Withdraw History, status: 1 APPLY … 7 SUCCESS, 8 FAILED, 9 CANCEL) в
/// статус ядра: 1–6, 10 → Pending (ждём), 7 → Sent. Принимает: код. Возвращает: статус или код (отказ / неизвестный —
/// разбирает вызывающий). Ошибок нет.
pub(super) fn withdraw_state(code: i64) -> Result<TransferStatus, i64> {
    match code {
        1..=6 | 10 => Ok(TransferStatus::Pending),
        7 => Ok(TransferStatus::Sent),
        other => Err(other),
    }
}

/// Хеш транзакции записи: txId или transHash (что непустое). Ошибок нет.
pub(super) fn hash(rec: &Value) -> Option<String> {
    num::text_opt(rec, "txId").or_else(|| num::text_opt(rec, "transHash"))
}

/// Перевод формата ядра из записи истории.
pub(super) fn transfer(
    ctx: &Ctx,
    rec: &Value,
    venue_ref: &str,
    status: TransferStatus,
) -> GatewayResult<Transfer> {
    transfer_of(ctx.venue(), rec, venue_ref, status)
}

/// Что делает: перевод формата ядра из записи истории (без окружения — для тестов на записях). Сеть — код netWork
/// записи, если он есть (живая запись deposit/hisrec 29.11.2026, tests/data/mexc_2026-11-29: «netWork»:«BASE» рядом с
/// «network»), иначе поле network (отображаемое имя; к коду — history_norm.rs). Принимает: площадку, запись, ID, статус.
/// Возвращает: перевод. Ошибки: BadResponse — нет coin или amount.
pub(super) fn transfer_of(
    venue: crate::core::types::VenueId,
    rec: &Value,
    venue_ref: &str,
    status: TransferStatus,
) -> GatewayResult<Transfer> {
    let ticker = num::text(rec, "coin")?;
    let fee = num::dec_opt(rec, "transactionFee")?
        .map(|f| Cost::new(CostKind::WithdrawFee, f, ticker.clone(), false));
    let network = num::text_opt(rec, "netWork")
        .or_else(|| num::text_opt(rec, "network"))
        .unwrap_or_default();
    Ok(Transfer {
        venue,
        asset: Asset {
            chain: None,
            ticker,
            contract: None,
        },
        network,
        amount: num::dec(rec, "amount")?,
        status,
        venue_ref: venue_ref.to_string(),
        tx_hash: hash(rec),
        fee,
        updated_at: Utc::now(),
    })
}
