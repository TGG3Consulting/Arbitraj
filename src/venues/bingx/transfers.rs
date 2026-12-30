//! Файл: venues/bingx/transfers.rs
//! Что делает: вывод с BingX, статус вывода и статус депозита.
//! Кто вызывает: mod.rs (функции контракта).
//! От чего зависит: rest.rs, num.rs, ctx.rs, core/types, gateway/{patience,tx_hash}.rs.
//! Настройки: venue.withdraw_wallet_type.
//! Решение 685: closed — сколько ещё закрыт путь вывода (ответ withdraw_closed контракта).
//! Решение 710: заявки на вывод — строго по одной (withdraw_turn.rs).
//!
//! Официальная документация (docs-v3 и api-ai-skills/spot-wallet):
//! - POST /openApi/wallets/v1/capital/withdraw/apply — coin, network, address, amount, walletType
//!   (1 фондовый, 2 стандартные фьючерсы, 3 бессрочные фьючерсы, 4 спот — так в английском тексте docs-v3; в китайском
//!   тексте той же страницы спот — 15; «When the funding account balance is insufficient, the system will automatically
//!   replenish funds from the spot account»), withdrawOrderId (свой ID, «less than 100 characters»); ответ data.id.
//! - GET /openApi/api/v3/capital/withdraw/history — голый массив; status 4 на проверке, 5 ошибка, 6 выполнен; info — причина.
//! - GET /openApi/api/v3/capital/deposit/hisrec — голый массив; status по docs-v3: 0 в процессе,
//!   6 есть в сети, 1 зачислен (в api-ai-skills значения иные — см. README адаптера).

use std::time::Duration;

use chrono::Utc;
use reqwest::Method;
use serde_json::Value;

use crate::core::types::{Asset, Cost, CostKind, Transfer, TransferStatus, WithdrawRequest};
use crate::gateway::contract::WithdrawClosed;
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::patience;
use crate::gateway::pending::PendingRef;
use crate::gateway::symbols_quote::LoadedQuote;
use crate::gateway::tx_hash::same;
use crate::storage::journal::Level;

use super::ctx::Ctx;
use super::errors::{self, Op};
use super::{num, rest};

/// Длина withdrawOrderId — «less than 100 characters» (официальная документация Withdraw).
const MAX_WITHDRAW_ORDER_ID: usize = 99;
/// Путь заявки на вывод.
const APPLY: &str = "/openApi/wallets/v1/capital/withdraw/apply";
/// Шаг между выводами — у ждавших открытия пути (685) и между любыми двумя заявками (710): лимит пути — 2 запроса/с на UID
/// (таблица лимитов BingX, https://bingx.com/en/support/articles/31103871611289); взят вдвое реже.
const APPLY_GAP: Duration = Duration::from_secs(1);

/// Ожидание хода короче этого в журнал не пишется.
const TURN_NOTE: Duration = Duration::from_millis(1);

/// Решение 685: сколько ещё закрыт путь вывода (100410 — rate_block.rs, 429 — rate_pause.rs). Только память. Возвращает: None — открыт.
/// Ошибок нет.
pub fn closed() -> Option<WithdrawClosed> {
    let ms = u64::try_from(super::rate_pause::own_left_ms(APPLY)).ok().filter(|ms| *ms > 0)?;
    Some(WithdrawClosed { left: Duration::from_millis(ms), gap: APPLY_GAP })
}

/// Вывод. withdrawOrderId — свой у каждой попытки (решение 231, как решение 114 у ордеров и вывод MEXC): метка попытки
/// (миллисекунды, 9 цифр) и идентификатор сделки ядра, только буквы и цифры («a combination of numbers and letters, with
/// a length of less than 100 characters»). Раньше это был номер сделки — одинаковый у всех выводов сделки (перегон,
/// возврат USDT), и поиск по нему мог найти чужой вывод.
/// Возвращает: перевод в статусе Pending с ID BingX. Ошибки: настройки, ключи, отказ BingX; OutcomeUnknown — с «чем
/// найти» (свой withdrawOrderId, решение 231).
/// Решение 684: вывод не ждёт паузу площадки — пауза идёт, значит RateLimited сразу и вывода нет, в том числе у кнопки:
/// за время ожидания цена уйдёт. Решение 685: ждёт не запрос, а сделка — ядро спрашивает closed().
pub async fn withdraw(ctx: &Ctx, quotes: &LoadedQuote, req: WithdrawRequest) -> GatewayResult<Transfer> {
    let wallet_type = ctx.int("venue.withdraw_wallet_type")?;
    let attempt = crate::gateway::attempt_ms::next().rem_euclid(1_000_000_000);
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
    let params = vec![
        ("coin", req.asset.ticker.clone()),
        ("network", req.network.clone()),
        ("address", req.address.clone()),
        ("amount", req.amount.normalize().to_string()),
        ("walletType", wallet_type.to_string()),
        ("withdrawOrderId", order_id.clone()),
    ];
    let lookup = PendingRef::withdraw(&order_id);
    // Решение 710: прошлая заявка счёта должна получить ответ. Путь закрыт (684) — отказ сразу, без очереди.
    let shut = || super::rate_pause::pause_left_ms(APPLY) > 0;
    if shut() {
        super::rate_pause::gate(APPLY).map_err(|e| ctx.tag(e))?;
    }
    // Решение 770: деньги — валюта списка биржи или нужная ядру (её убрали из списка, а возврат ею не кончен): уступает ход выводу монет.
    let t = &req.asset.ticker;
    let listed = crate::settings::venue_quotes::list(&ctx.settings, ctx.at()).is_ok_and(|q| q.contains(t));
    let coin = !listed && !ctx.quote_asset().is_ok_and(|main| quotes.money(&main, t));
    let (turn, waited) = super::withdraw_turn::take(coin, APPLY_GAP, shut).await;
    let post = Box::pin(rest::signed(
        ctx,
        Method::POST,
        APPLY,
        params,
        Op::Withdraw,
    ));
    let answer = patience::scope(Duration::ZERO, post).await;
    // Ответ биржи или неизвестный исход — запрос уходил; прочие отказы местные (пауза, ключи, нет соединения).
    if answer.as_ref().is_err_and(|e| e.raw.is_none() && e.code != ErrorCode::OutcomeUnknown) {
        turn.unsent();
    } else {
        drop(turn);
    }
    if waited >= TURN_NOTE {
        let (t, id, ms) = (&req.asset.ticker, &req.deal_id, waited.as_millis());
        let m = format!("Вывод {t} сделки {id}: ждали очередь выводов {ms} мс (решение 710)");
        ctx.log(Level::Info, "venue.withdraw_turn", m).await;
    }
    let data = answer.map_err(|e| e.pending(lookup.clone()))?;
    // HTTP успешен, а data.id нет — вывод мог быть создан: итог неизвестен с «чем найти» (повтор дал бы второй вывод).
    // Раньше здесь была BadResponse (num::text), по которой правила шлюза могли повторить вывод.
    let venue_ref = num::text_opt(&data, "id").ok_or_else(|| {
        let m = format!("Вывод {order_id}: ответ без id — итог неизвестен");
        ctx.tag(GatewayError::new(ErrorCode::OutcomeUnknown, None, m))
            .with_raw(data.to_string())
            .pending(lookup.clone())
    })?;
    Ok(Transfer {
        venue: ctx.venue(),
        asset: req.asset,
        network: req.network,
        amount: req.amount,
        status: TransferStatus::Pending,
        venue_ref,
        tx_hash: None,
        fee: None, // станет известна из истории выводов (transactionFee)
        updated_at: Utc::now(),
    })
}

/// Статус вывода по ID BingX. 4 → Pending, 5 → Rejected (причина в журнале шлюза), 6 → Sent.
/// Ошибки: вывод не найден, неизвестный статус, связь.
pub async fn withdrawal_status(ctx: &Ctx, id: &str) -> GatewayResult<Transfer> {
    // Решение 496: история выводов — общий на процесс интервал запросов (rate_block.rs).
    super::rate_block::spaced(ctx).await;
    let data = rest::signed(
        ctx,
        Method::GET,
        "/openApi/api/v3/capital/withdraw/history",
        vec![("id", id.to_string())],
        Op::Other,
    )
    .await?;
    let rec = data.as_array().and_then(|a| {
        a.iter()
            .find(|r| num::text_opt(r, "id").as_deref() == Some(id))
    });
    let rec = rec.ok_or_else(|| {
        ctx.tag(GatewayError::new(
            ErrorCode::BadResponse,
            None,
            format!("Вывод {id} не найден в истории BingX"),
        ))
    })?;
    let status = match num::int(rec, "status")? {
        4 => TransferStatus::Pending,
        5 => {
            let info = num::text_opt(rec, "info").unwrap_or_default();
            return Err(ctx.tag(
                GatewayError::new(
                    ErrorCode::WithdrawRejected,
                    None,
                    format!("BingX отклонил вывод {id}: {info}"),
                )
                .with_raw(rec.to_string()),
            ));
        }
        6 => TransferStatus::Sent,
        other => {
            return Err(errors::bad(
                &format!("неизвестный статус вывода {other}"),
                &rec.to_string(),
            ));
        }
    };
    transfer(ctx, rec, id, status)
}

/// Статус депозита по хешу транзакции (сравнение — gateway::tx_hash::same: регистр, «0x», «:индекс» не важны;
/// решение 118, Я-16). По docs-v3: 0 → Sent, 6 → Sent (в сети), 1 → Credited (при confirmTimes — только полном).
/// Ошибки: депозит не найден (ещё не виден бирже), неизвестный статус, связь.
pub async fn deposit_status(ctx: &Ctx, asset: &Asset, tx_hash: &str) -> GatewayResult<Transfer> {
    let data = rest::signed(
        ctx,
        Method::GET,
        "/openApi/api/v3/capital/deposit/hisrec",
        vec![("coin", asset.ticker.clone())],
        Op::Other,
    )
    .await?;
    let rec = data.as_array().and_then(|a| {
        a.iter()
            .find(|r| num::text_opt(r, "txId").is_some_and(|t| same(&t, tx_hash)))
    });
    let rec = rec.ok_or_else(|| {
        ctx.tag(GatewayError::new(
            ErrorCode::DepositNotCredited,
            None,
            format!("Депозит {tx_hash} пока не виден BingX"),
        ))
    })?;
    let status = match num::int(rec, "status")? {
        0 | 6 => TransferStatus::Sent,
        // Официальные источники расходятся в значении 1 (docs-v3: «зачислен», api-ai-skills: «не зачислен»). Принято по
        // docs-v3 (README адаптера: новее, реальный пример status 1 при confirmTimes 2/2). Есть confirmTimes «x/y» —
        // зачислено только при x ≥ y; поля нет — итог по status документации docs-v3: 1 = зачислен (аудит круга Base
        // 29.11.2026: без поля зачисления не было бы никогда). Поле есть, но не вида «x/y» — ещё не зачислено.
        1 => match confirmations_complete(rec) {
            Some(false) => TransferStatus::Sent,
            Some(true) | None => TransferStatus::Credited,
        },
        other => {
            return Err(errors::bad(
                &format!("неизвестный статус депозита {other}"),
                &rec.to_string(),
            ));
        }
    };
    transfer(ctx, rec, tx_hash, status)
}

/// Перевод формата ядра из записи истории.
fn transfer(
    ctx: &Ctx,
    rec: &Value,
    venue_ref: &str,
    status: TransferStatus,
) -> GatewayResult<Transfer> {
    let ticker = num::text(rec, "coin")?;
    // transactionFee — только в истории выводов (docs-v3), у депозита его нет.
    let fee = num::dec_opt(rec, "transactionFee")?
        .map(|f| Cost::new(CostKind::WithdrawFee, f, ticker.clone(), false));
    Ok(Transfer {
        venue: ctx.venue(),
        asset: Asset {
            chain: None,
            ticker,
            contract: None,
        },
        network: num::text_opt(rec, "network").unwrap_or_default(),
        amount: num::dec(rec, "amount")?,
        status,
        venue_ref: venue_ref.to_string(),
        tx_hash: num::text_opt(rec, "txId"),
        fee,
        updated_at: Utc::now(),
    })
}

/// Набраны ли все подтверждения (docs-v3 deposit/hisrec, поле confirmTimes «x/y»). Принимает: запись. Возвращает:
/// None — поля нет; Some(true) — x ≥ y; Some(false) — меньше или не вида «x/y». Ошибок нет.
pub(super) fn confirmations_complete(rec: &Value) -> Option<bool> {
    let ct = num::text_opt(rec, "confirmTimes")?;
    let Some((done, need)) = ct.split_once('/') else {
        return Some(false);
    };
    Some(
        match (done.trim().parse::<u64>(), need.trim().parse::<u64>()) {
            (Ok(d), Ok(n)) => n > 0 && d >= n,
            _ => false,
        },
    )
}

#[cfg(test)]
mod tests {
    use super::confirmations_complete;
    use serde_json::json;

    /// Форма записи — пример docs-v3 deposit/hisrec (status 1, confirmTimes «2/2»).
    #[test]
    fn confirm_times_or_status_decides() {
        assert_eq!(
            confirmations_complete(&json!({"status":1,"confirmTimes":"2/2"})),
            Some(true)
        );
        assert_eq!(
            confirmations_complete(&json!({"status":1,"confirmTimes":"1/12"})),
            Some(false)
        );
        assert_eq!(
            confirmations_complete(&json!({"status":1,"confirmTimes":"x"})),
            Some(false)
        );
        assert_eq!(confirmations_complete(&json!({"status":1})), None);
    }
}
