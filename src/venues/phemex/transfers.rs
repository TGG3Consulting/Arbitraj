//! Файл: venues/phemex/transfers.rs
//! Что делает: вывод с Phemex по сети и его статус. Своего ID у вывода Phemex нет — при неизвестном итоге создания
//! вывод ищется в истории по монете, сети, адресу, сумме и времени отправки (same_rows); ровно одна свободная запись —
//! он, иначе «итог неизвестен» с «чем найти» (решение 619): ядро ищет дальше тем же правилом (resolve.rs). Статус —
//! из одной страницы истории на все выводы (history_page.rs, К15).
//! Кто вызывает: mod.rs (функции контракта), resolve.rs (matches).
//! От чего зависит: rest.rs, history.rs, num.rs, symbols.rs, ctx.rs, errors.rs, core/types.
//! Настройки: через history.rs — venue.history_rows [phemex] (поиск и статус вывода — проверяется ДО отправки, урок 7);
//! через history_page.rs — venue.status_poll_ms [phemex] (одна страница статусов на интервал); venue.recv_window_ms — допуск
//! часов при поиске вывода с неизвестным итогом.
//!
//! Официально (Deposit And Withdraw REST API, https://phemex-docs.github.io/):
//! - Endpoint Security Type: ключ «Read & Trade & Withdraw permission, and IP Address is mandatory», «Only main account
//!   can request withdrawal», «Only withdrawal address already added in the "withdrawal address list" on web would be
//!   allowed» — адреса вывода (кошелёк бота, адреса других бирж) заранее в кабинет (урок 19).
//! - Create withdraw request POST /phemex-withdraw/wallets/api/createWithdraw?currency=&address=&amount=&chainName=
//!   (#create-withdraw-request) — amount «withdraw amount» строкой; ответ data {id, amountRv «receive amount», feeRv,
//!   status}. Входит ли комиссия в amount, прямо не сказано (asset/info: amount — «withdraw amount with fee», есть
//!   receiveAmountRv) — проверить малым выводом, вопрос Тиграну.
//! - Withdraw status (#withdraw-status): Success «Done», Rejected, Security Checking, Security check failed, Pending
//!   Review, Address Risk, Expired, Cancelled, Pending Transfer. В примере истории — «Succeed» (противоречие с таблицей
//!   — принимаются оба, урок 2). Запроса одного вывода по id нет — ищется в истории (history.rs).

use chrono::Utc;
use reqwest::Method;
use serde_json::Value;

use crate::core::types::{Cost, CostKind, Transfer, TransferStatus, WithdrawRequest};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::own_op;
use crate::gateway::pending::PendingRef;
use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::errors::Op;
use super::symbols::Symbols;
use super::{history, history_page, num, rest};

/// Путь истории выводов.
pub const HIST: &str = "/phemex-withdraw/wallets/api/withdrawHist";

/// Вывод. Принимает: запрос ядра (сеть — chainName справочника). Возвращает: перевод Pending с id Phemex.
/// Ошибки: число записей истории не задано, отказ Phemex, «итог неизвестен» (и не найден однозначно).
pub async fn withdraw(ctx: &Ctx, symbols: &Symbols, req: WithdrawRequest) -> GatewayResult<Transfer> {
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
    // Урок 7: поиск вывода после отправки нужен истории — проверяется до денег.
    history::rows(ctx)?;
    let slack = slack_ms(ctx)?;
    let q = vec![
        ("currency", req.asset.ticker.clone()),
        ("address", req.address.clone()),
        ("amount", req.amount.normalize().to_string()),
        ("chainName", req.network.clone()),
    ];
    let sent_ms = Utc::now().timestamp_millis();
    let key = own_op::label(sent_ms, &req.deal_id);
    let pending = PendingRef { sent_at_s: Some(sent_ms.div_euclid(1000)), ..PendingRef::withdraw(&key) };
    let path = "/phemex-withdraw/wallets/api/createWithdraw";
    let terms = own_op::terms(&req, req.amount);
    own_op::begin(&ctx.venue(), &key, &terms);
    let sent = rest::signed(ctx, Method::POST, path, q, None, Op::Withdraw).await;
    let (venue_ref, fee) = match sent {
        Ok(d) => match num::text_opt(&d, "id") {
            Some(id) => (id, fee_of(ctx, &d).await),
            None => {
                let msg = "Вывод Phemex: ответ без id — итог неизвестен".to_string();
                let e = ctx.tag(GatewayError::new(ErrorCode::OutcomeUnknown, None, msg));
                return Err(e.with_raw(d.to_string()).pending(pending));
            }
        },
        Err(e) if e.code == ErrorCode::OutcomeUnknown => {
            let ids = matches(ctx, symbols, &req, (sent_ms.div_euclid(1000), slack)).await.unwrap_or_default();
            match own_op::one(&ctx.venue(), &key, &terms, ids).ok().flatten() {
                Some(id) => (id, None),
                None => return Err(e.pending(pending)),
            }
        }
        Err(e) => {
            own_op::refused(&ctx.venue(), &key);
            return Err(e);
        }
    };
    // Этот ID занят (решение 619), а страница статусов без него — устарела.
    if let Some(m) = own_op::claim(&ctx.venue(), &venue_ref, &key) {
        ctx.log(Level::Error, "venue.transfer", m).await;
    }
    history_page::stale(HIST, "");
    Ok(Transfer {
        venue: ctx.venue(),
        asset: req.asset.clone(),
        network: req.network,
        amount: req.amount,
        status: TransferStatus::Pending,
        venue_ref,
        tx_hash: None,
        fee: fee.map(|f| Cost::new(CostKind::WithdrawFee, f, req.asset.ticker, false)),
        updated_at: Utc::now(),
    })
}

/// Комиссия принятого вывода. Решение 611: ответ с id — вывод принят; комиссию не разобрать — запись в журнал, а не ошибка,
/// по которой вывод повторился бы. Принимает: ответ с id. Возвращает: комиссию или None. Ошибок нет.
async fn fee_of(ctx: &Ctx, d: &Value) -> Option<rust_decimal::Decimal> {
    match num::dec_opt(d, "feeRv") {
        Ok(fee) => fee,
        Err(e) => {
            let m = format!("Вывод Phemex принят, комиссия не разобрана: {}", e.message);
            ctx.log(Level::Warn, "venue.transfer", m).await;
            None
        }
    }
}

/// Допуск часов при поиске вывода, мс (venue.recv_window_ms). Читается до отправки (решение 398). Ошибка: не задана.
pub fn slack_ms(ctx: &Ctx) -> GatewayResult<i64> {
    Ok(i64::try_from(ctx.int("venue.recv_window_ms")?).unwrap_or(i64::MAX))
}

/// Что делает: id выводов истории с теми же реквизитами, поданных не раньше отправки (same_rows). Принимает: окружение,
/// справочник (масштаб монеты), исходный запрос, время отправки (Unix, с) и допуск (мс). Ошибки: запрос, масштаба нет.
pub async fn matches(ctx: &Ctx, symbols: &Symbols, req: &WithdrawRequest, sent: (i64, i64)) -> GatewayResult<Vec<String>> {
    let scale = symbols.scale(ctx, &req.asset.ticker)?;
    let q = vec![("currency", req.asset.ticker.clone()), ("chainName", req.network.clone())];
    let list = history::fetch(ctx, HIST, q).await?;
    Ok(same_rows(&list, req, scale, sent))
}

/// Что делает: записи той же монеты и сети на тот же адрес с той же суммой, поданные не раньше отправки с допуском
/// часов (срок подписанного запроса venue.recv_window_ms; прежний такой же вывод бота отсеивает own_op::one). amountEv — «received amount», feeEv —
/// «withdraw real fee», а входит ли комиссия в amount запроса, документация не говорит: годится и amountEv, и amountEv +
/// feeEv. Принимает: записи, запрос, масштаб монеты, время отправки (Unix, с) и допуск
/// (мс). Возвращает: id. Ошибок нет.
pub fn same_rows(list: &[Value], req: &WithdrawRequest, scale: u32, (sent_s, slack): (i64, i64)) -> Vec<String> {
    let is = |r: &Value, f: &str, want: &str| num::text_opt(r, f).is_some_and(|v| v.eq_ignore_ascii_case(want));
    let ev = |r: &Value, f: &str| num::scaled_opt(r, f, scale).ok().flatten();
    list.iter()
        .filter(|r| is(r, "currency", &req.asset.ticker) && is(r, "chainName", &req.network) && is(r, "address", &req.address))
        .filter(|r| ev(r, "amountEv").is_some_and(|a| a == req.amount || a + ev(r, "feeEv").unwrap_or_default() == req.amount))
        .filter(|r| own_op::since(Some(sent_s), r.get("submitedAt").and_then(num::to_int).and_then(|t| i64::try_from(t).ok()), slack))
        .filter_map(|r| num::text_opt(r, "id"))
        .collect()
}

/// Статус вывода по id. Pending Transfer / Security Checking / Pending Review → Pending; Success (Succeed) → Sent (хеш
/// txHash); Cancelled → Cancelled; Rejected, Security check failed, Address Risk, Expired → отказ.
/// Ошибки: не найден, неизвестный статус, число записей не задано, связь.
pub async fn withdrawal_status(ctx: &Ctx, symbols: &Symbols, id: &str) -> GatewayResult<Transfer> {
    symbols.ensure_fresh(ctx).await?;
    let list = history_page::rows(ctx, HIST, "", vec![]).await?;
    let rec = list
        .iter()
        .find(|r| num::text_opt(r, "id").as_deref() == Some(id))
        .ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::BadResponse,
                None,
                format!("Phemex: вывод {id} не найден в последних записях (venue.history_rows)"),
            ))
        })?;
    let status = match num::text(rec, "status")?.as_str() {
        "Pending Transfer" | "Security Checking" | "Pending Review" => TransferStatus::Pending,
        "Success" | "Succeed" => TransferStatus::Sent,
        "Cancelled" => TransferStatus::Cancelled,
        s @ ("Rejected" | "Security check failed" | "Address Risk" | "Expired") => {
            let msg = format!("Phemex: вывод {id} — {s}");
            return Err(ctx.tag(
                GatewayError::new(ErrorCode::WithdrawRejected, None, msg).with_raw(rec.to_string()),
            ));
        }
        other => {
            return Err(super::errors::bad(
                &format!("неизвестный статус вывода {other}"),
                &rec.to_string(),
            ));
        }
    };
    history::transfer(ctx, symbols, rec, id, status)
}
