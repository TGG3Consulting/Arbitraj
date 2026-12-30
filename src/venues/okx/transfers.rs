//! Файл: venues/okx/transfers.rs
//! Что делает: вывод с OKX в сеть и его статус; поиск вывода по своему clientId при неизвестном итоге. Вывод идёт только
//! с Funding — перед ним сумма переводится с Trading (fund_move.rs, venue.withdraw_from_trade). Комиссия OKX списывается
//! сверх amt («Withdrawal fees are not included in amt»), а ядро считает «дойдёт сумма минус комиссия» и «уйдёт сумма»
//! (core/credit_expect.rs) — поэтому amt = сумма ядра − fee справочника, вниз до wdTickSz знаков.
//! Кто вызывает: mod.rs (функции контракта).
//! От чего зависит: rest.rs, num.rs, ctx.rs, errors.rs, wallet.rs (chain, fee, minWd, wdTickSz), fund_move.rs.
//! Решение 577: защита чужих денег на Funding и метка вывода в книге до POST (gateway/fund_book_withdraw.rs).
//! Настройки: через fund_move.rs — venue.withdraw_from_trade, venue.transfer_poll_ms, venue.transfer_wait_ms [okx].
//!
//! Официально (https://www.okx.com/docs-v5/en/, «Funding Account → REST API»):
//! - «Withdrawal» POST /api/v5/asset/withdrawal (6 запросов/с, User ID; право Withdraw): ccy, amt, dest «4: on-chain
//!   withdrawal», toAddr («toAddr should be a trusted address/account» — адрес должен быть в списке проверенных в WEB/APP,
//!   иначе 58207), chain, clientId («up to 32 characters», буквы и цифры); rcvrInfo — «For the specific entity users …
//!   required» (58237; для сущности Тиграна — вопрос, не отправляется); ответ wdId, clientId.
//! - «Get withdrawal history» GET /api/v5/asset/withdrawal-history (wdId, clientId): state -3 «canceling», -2 «canceled»,
//!   -1 «failed», 0 «waiting withdrawal», 1, 4–10, 12, 15–17, 19 — ожидание и проверки, 2 «success»; txId, fee, amt, chain.
//!   «Final stage» — только -2, -1 и 2; -3 — «Stage 2: withdrawal in progress» (сверено 24.12.2026).

use chrono::Utc;
use rust_decimal::{Decimal, RoundingStrategy};
use serde_json::{Value, json};

use crate::core::types::{Asset, Cost, CostKind, Transfer, TransferStatus, WithdrawRequest};
use crate::gateway::{errors::{ErrorCode, GatewayError, GatewayResult}, unsent::BeforeSend};
use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::errors::{self, Op};
use super::networks_parse::core_network;
use super::{fund_move, num, rest, wallet};
use crate::gateway::fund_book_withdraw;

/// Предел clientId — официально «up to 32 characters».
const MAX_CLIENT_ID: usize = 32;
/// dest вывода в сеть — «4: on-chain withdrawal».
const ON_CHAIN: &str = "4";
const HISTORY: &str = "/api/v5/asset/withdrawal-history";

/// Вывод. Принимает: запрос ядра (сеть — сеть ядра). Возвращает: перевод Pending с wdId.
/// Ошибки: сумма меньше комиссии/минимума, перевод 18 → 6 не прошёл, отказ OKX, «итог неизвестен» (и не найден).
pub async fn withdraw(ctx: &Ctx, req: WithdrawRequest) -> GatewayResult<Transfer> {
    let reject = |m: String| ctx.tag(GatewayError::new(ErrorCode::WithdrawRejected, None, m));
    if req.deal_id.is_empty() || req.amount <= Decimal::ZERO {
        return Err(reject(format!(
            "Вывод не отправлен: пустой ID сделки или сумма {} не больше нуля",
            req.amount
        )));
    }
    let (chain, info) = wallet::chain(ctx, &req.asset.ticker, &req.network).await.before_send()?;
    let fee = info
        .withdraw_fee
        .ok_or_else(|| reject("Вывод не отправлен: комиссия вывода (fee) не пришла".into()))?;
    let mut amt = req.amount - fee;
    if let Some(dp) = info.withdraw_precision {
        amt = amt.round_dp_with_strategy(dp, RoundingStrategy::ToZero);
    }
    if amt <= Decimal::ZERO || info.withdraw_min.is_some_and(|m| amt < m) {
        return Err(reject(format!(
            "Вывод не отправлен: {} − комиссия {fee} = {amt} {} — меньше минимума minWd {:?}",
            req.amount, req.asset.ticker, info.withdraw_min
        )));
    }
    if let Some(m) = fund_move::to_funding(ctx, &req.asset.ticker, req.amount).await.before_send()? {
        ctx.log(Level::Info, "venue.transfer", m).await;
    }
    // Решение 577 (I3): свои деньги этой записи на Funding на месте — без чужих.
    let key = crate::gateway::fund_book_scope::key(&ctx.venue().0, &req.asset.ticker);
    let own = fund_book_withdraw::own(&key).map_err(|e| ctx.tag(e))?;
    if own > Decimal::ZERO {
        let free = super::fund_lookup::funding_free(ctx, &req.asset.ticker).await.before_send()?;
        fund_book_withdraw::covered(&key, own, free).map_err(|e| ctx.tag(e))?;
    }
    // Свой ID попытки (решение 114): миллисекунды в начале (обрезка не съест), номер сделки — для поиска.
    let attempt = crate::gateway::attempt_ms::next().rem_euclid(1_000_000_000);
    let client_id: String = format!("w{attempt:09}{}", req.deal_id)
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(MAX_CLIENT_ID)
        .collect();
    let body = json!({
        "ccy": req.asset.ticker,
        "amt": amt.normalize().to_string(),
        "dest": ON_CHAIN,
        "toAddr": req.address,
        "chain": chain,
        "clientId": client_id,
    });
    // Решение 577: метка вывода (clientId) — в книге ДО POST.
    let guard = fund_book_withdraw::begin(&key, &client_id, &req).map_err(|e| ctx.tag(e))?;
    let sent = rest::post(ctx, "/api/v5/asset/withdrawal", body, Op::Withdraw).await;
    let sent = sent.and_then(|d| {
        rest::first(&d, "withdrawal")
            .ok()
            .and_then(|r| num::text_opt(r, "wdId"))
            .ok_or_else(|| {
                let msg = format!("Вывод {client_id}: ответ без wdId — итог неизвестен");
                ctx.tag(GatewayError::new(ErrorCode::OutcomeUnknown, None, msg))
                    .with_raw(d.to_string())
            })
    });
    let venue_ref = match sent {
        Ok(id) => id,
        Err(e) if e.code == ErrorCode::OutcomeUnknown => match find(ctx, &client_id).await {
            Some(id) => id,
            None => {
                fund_book_withdraw::unknown(guard, &e.message);
                return Err(e);
            }
        },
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
        fee: Some(Cost::new(
            CostKind::WithdrawFee,
            fee,
            info.asset.ticker,
            false,
        )),
        updated_at: Utc::now(),
    })
}

/// wdId по своему clientId («Get withdrawal history», clientId). None — не найден или сбой.
pub(super) async fn find(ctx: &Ctx, client_id: &str) -> Option<String> {
    let data = rest::get(ctx, HISTORY, vec![("clientId", client_id.to_string())])
        .await
        .ok()?;
    data.as_array()?
        .iter()
        .find(|r| num::text_opt(r, "clientId").as_deref() == Some(client_id))
        .and_then(|r| num::text_opt(r, "wdId"))
}

/// Статус вывода по wdId (status). Ошибки: не найден, связь, отказ.
pub async fn withdrawal_status(ctx: &Ctx, id: &str) -> GatewayResult<Transfer> {
    let data = rest::get(ctx, HISTORY, vec![("wdId", id.to_string())]).await?;
    let rec = rest::first(&data, "withdrawal-history")?;
    let status = status(id, rec).map_err(|e| ctx.tag(e))?;
    transfer(ctx, rec, id, status)
}

/// Состояние записи вывода → статус ядра: 2 → Sent; отказ — только окончательные -1 и -2; -3 (отмена ещё идёт) и прочее → Pending.
/// Ошибки: WithdrawRejected — отказ; BadResponse — в записи нет state.
pub fn status(id: &str, rec: &Value) -> GatewayResult<TransferStatus> {
    let refused = |m: &str| {
        let text = format!("OKX: вывод {id} — {m}");
        Err(GatewayError::new(ErrorCode::WithdrawRejected, None, text).with_raw(rec.to_string()))
    };
    match num::text_opt(rec, "state").as_deref() {
        Some("2") => Ok(TransferStatus::Sent),
        Some("-1") => refused("failed (state -1)"),
        Some("-2") => refused("canceled (state -2)"),
        Some(_) => Ok(TransferStatus::Pending),
        None => Err(errors::bad("в записи вывода нет state", &rec.to_string())),
    }
}

/// Перевод формата ядра из записи вывода. Ошибки: нет ccy или amt.
fn transfer(
    ctx: &Ctx,
    rec: &Value,
    venue_ref: &str,
    status: TransferStatus,
) -> GatewayResult<Transfer> {
    let ticker = num::text(rec, "ccy")?;
    let fee_amt = num::dec_opt(rec, "fee")?;
    let fee = fee_amt.map(|f| Cost::new(CostKind::WithdrawFee, f, ticker.clone(), false));
    let chain = num::text_opt(rec, "chain").unwrap_or_default();
    Ok(Transfer {
        venue: ctx.venue(),
        network: core_network(&ticker, &chain),
        asset: Asset {
            chain: None,
            ticker,
            contract: None,
        },
        // Сумма ядра — списание целиком (amt + fee: «fees are not included in amt»), как в запросе вывода.
        amount: num::dec(rec, "amt")? + fee_amt.unwrap_or(Decimal::ZERO),
        status,
        venue_ref: venue_ref.to_string(),
        tx_hash: num::text_opt(rec, "txId"),
        fee,
        updated_at: Utc::now(),
    })
}
