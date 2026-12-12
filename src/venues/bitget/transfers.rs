//! Файл: venues/bitget/transfers.rs
//! Что делает: вывод с Bitget по сети (on_chain) со своим clientOid (новым на каждую попытку) и его статус; при
//! неизвестном итоге — поиск вывода по clientOid. Перед выводом, если включено, сумма переводится со спота на фонд
//! (fund_move.rs).
//! Кто вызывает: mod.rs (функции контракта).
//! От чего зависит: rest.rs, records.rs, num.rs, ctx.rs, errors.rs, fund_move.rs, core/types.
//! Настройки: venue.history_window_s [bitget] (поиск и статус вывода — проверяется ДО отправки, урок 7); через
//! fund_move.rs — venue.withdraw_from_trade [bitget].
//!
//! Официально (https://www.bitget.com/docs/catalog/classic-spot-account/classic-spot-account):
//! - Withdraw POST /api/v2/spot/wallet/withdrawal («5 req/sec/UID»; право Withdraw — wwow; «withdraw coins through a
//!   whitelisted IP address») — coin*, transferType* on_chain, address*, chain (обязателен для on_chain), size*,
//!   clientOid; ответ data {orderId, clientOid}. Адрес должен быть в адресной книге кабинета, иначе код 11000
//!   «Withdrawal whitelist is enabled» (урок 19). Входит ли комиссия в size или списывается сверху — не описано
//!   (вопрос Тиграну, проверить малым выводом).
//! - Get Withdrawal Records GET /api/v2/spot/wallet/withdrawal-records — orderId / clientOid («when passed, other
//!   parameters are ignored»; startTime и endTime всё равно обязательны); status «pending: Pending preliminary
//!   examination», «fail», «success»; tradeId — хеш при dest = on_chain; fee. Поле chain записи — в формате chain
//!   GET /api/v2/spot/public/coins (Classic changelog 16.06.2026) — то же имя сети, что venue.base_network.
//! - Явный отказ POST после spot → p2p — возврат p2p → spot (fund_move::undo_funding); статус для заявки — окно от
//!   времени заявки (withdrawal_status_since), сеть и тикер заявки (mod.rs withdrawal_status_for).
//! - Расчётный круг Base: clientOid («Client-defined unique ID») сохраняется до отправки через settlement_intent;
//!   сверка после потери ответа — тот же поиск по clientOid в истории выводов (resolve.rs).

use chrono::Utc;
use reqwest::Method;
use serde_json::{Value, json};

use crate::core::types::{Transfer, TransferStatus, WithdrawRequest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::pending::PendingRef;
use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::errors::Op;
use super::{fund_move, num, order_rules, records, rest};
use crate::gateway::fund_book_withdraw;

/// Путь истории выводов.
const RECORDS: &str = "/api/v2/spot/wallet/withdrawal-records";

/// Вывод. Принимает: запрос ядра (сеть — chain справочника). Возвращает: перевод Pending с orderId Bitget.
/// Ошибки: окно поиска не задано, перевод spot → p2p не прошёл, отказ Bitget, «итог неизвестен» (и не найден).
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
    records::window(ctx)?;
    let client_oid = order_rules::client_oid('w', &req.deal_id);
    // Расчётный круг Base (gateway/settlement_intent.rs): свой clientOid сохраняется ДО любых действий с деньгами —
    // и до перевода spot → p2p, и до POST. Только выигравший запись идёт дальше; повтор шага ядро ведёт сверкой по
    // этому clientOid (resolve.rs), а не новым выводом и не вторым переводом. Вне круга порядок прежний.
    if crate::gateway::settlement_intent::active() {
        crate::gateway::settlement_intent::before_send(&PendingRef::withdraw(&client_oid)).await?;
    }
    let moved = fund_move::to_funding(ctx, &req.asset.ticker, req.amount).await?;
    if let Some(m) = &moved {
        ctx.log(Level::Info, "venue.transfer", m.clone()).await;
    }
    // Решение 518 (I3): свои деньги этой записи на p2p на месте; метка вывода (clientOid) — в книге ДО POST.
    let key = crate::gateway::fund_book_scope::key(&ctx.venue().0, &req.asset.ticker);
    let own = fund_book_withdraw::own(&key).map_err(|e| ctx.tag(e))?;
    if own > rust_decimal::Decimal::ZERO {
        let free = super::all_balances::funding_free(ctx, &req.asset.ticker).await?;
        fund_book_withdraw::covered(&key, own, free).map_err(|e| ctx.tag(e))?;
    }
    let guard = fund_book_withdraw::begin(&key, &client_oid, &req).map_err(|e| ctx.tag(e))?;
    let body = json!({
        "coin": req.asset.ticker,
        "transferType": "on_chain",
        "address": req.address,
        "chain": req.network,
        "size": req.amount.normalize().to_string(),
        "clientOid": client_oid,
    });
    let path = "/api/v2/spot/wallet/withdrawal";
    let sent = rest::signed(ctx, Method::POST, path, vec![], Some(body), Op::Withdraw).await;
    let sent = sent.and_then(|d| {
        num::text_opt(&d, "orderId").ok_or_else(|| {
            let msg = format!("Вывод {client_oid}: ответ без orderId — итог неизвестен");
            ctx.tag(GatewayError::new(ErrorCode::OutcomeUnknown, None, msg))
                .with_raw(d.to_string())
        })
    });
    let venue_ref = match sent {
        Ok(id) => id,
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            // Решение 231: «чем найти» — свой clientOid (ядро поищет ещё, outcome_resolve.rs).
            let e = e.pending(PendingRef::withdraw(&client_oid));
            match find(ctx, ("clientOid", client_oid.clone())).await {
                Ok(Some(r)) if num::text_opt(&r, "orderId").is_some() => {
                    num::text_opt(&r, "orderId").unwrap_or_default()
                }
                _ => {
                    fund_book_withdraw::unknown(guard, &e.message);
                    return Err(e);
                }
            }
        }
        // Явный отказ: вывод не создан — свои деньги этой записи на p2p (книга) возвращаются на spot (аудит круга Base
        // 29.11.2026; решение 518 — сумма по книге, успех закрывает запись).
        Err(e) if own > rust_decimal::Decimal::ZERO => {
            fund_book_withdraw::refused(guard);
            return Err(fund_move::undo_funding(ctx, &req.asset.ticker, own, e).await);
        }
        Err(e) => {
            fund_book_withdraw::refused(guard);
            return Err(e);
        }
    };
    fund_book_withdraw::accepted(guard);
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

/// Запись вывода по orderId или clientOid в окне. Ok(None) — не найдена. Ошибки: сбой запроса остаётся сбоем (аудит
/// круга Base 29.11.2026: раньше сбой читался как «не найден»).
pub(super) async fn find(ctx: &Ctx, by: (&'static str, String)) -> GatewayResult<Option<Value>> {
    let key = by.0;
    let want = by.1.clone();
    let list = records::fetch(ctx, RECORDS, vec![by]).await?;
    // Запрос уже отфильтрован по ключу («when passed, other parameters are ignored»); поле в записи может не прийти
    // (clientOid в перечне полей записи не назван) — тогда берётся запись ответа, иначе поле должно совпасть.
    Ok(list
        .into_iter()
        .find(|r| num::text_opt(r, key).is_none_or(|v| v == want)))
}

/// Статус вывода по orderId. pending → Pending; success → Sent (хеш tradeId); fail → отказ.
/// Ошибки: не найден, неизвестный статус, окно не задано, связь.
pub async fn withdrawal_status(ctx: &Ctx, id: &str) -> GatewayResult<Transfer> {
    withdrawal_status_since(ctx, id, None).await
}

/// Что делает: статус вывода по orderId; since_ms — время заявки (окно запроса начинается не позже неё, records::
/// fetch_from). Не найден — явный итог с промежутком поиска (BadResponse, ядро пишет его в хронологию).
/// Принимает: orderId, since_ms. Возвращает и ошибки — как withdrawal_status.
pub async fn withdrawal_status_since(
    ctx: &Ctx,
    id: &str,
    since_ms: Option<i64>,
) -> GatewayResult<Transfer> {
    let q = vec![("orderId", id.to_string())];
    let list = records::fetch_from(ctx, RECORDS, q, since_ms).await?;
    let rec = list
        .iter()
        .find(|r| num::text_opt(r, "orderId").as_deref() == Some(id))
        .ok_or_else(|| {
            let from = since_ms.map_or("окно venue.history_window_s".to_string(), |s| {
                format!("с заявки {s} мс и окно venue.history_window_s")
            });
            ctx.tag(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                format!("Bitget: вывод {id} не найден в истории выводов ({from}) — сверка вручную"),
            ))
        })?;
    let status = match num::text(rec, "status")?.as_str() {
        "pending" => TransferStatus::Pending,
        "success" => TransferStatus::Sent,
        "fail" => {
            return Err(ctx.tag(
                GatewayError::new(
                    ErrorCode::WithdrawRejected,
                    None,
                    format!("Bitget: вывод {id} — fail"),
                )
                .with_raw(rec.to_string()),
            ));
        }
        other => {
            return Err(super::errors::bad(
                &format!("неизвестный статус вывода {other}"),
                &rec.to_string(),
            ));
        }
    };
    records::transfer(ctx, rec, id, status)
}
