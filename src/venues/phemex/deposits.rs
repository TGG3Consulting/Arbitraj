//! Файл: venues/phemex/deposits.rs
//! Что делает: статус депозита Phemex по хешу транзакции: последние записи депозитов монеты — решение 562 (Р15): одна
//! общая страница монеты на всех ждущих (deposit_page.rs), сравнение txHash с хешем (gateway::tx_hash::same) — read.
//! Кто вызывает: mod.rs (deposit_status).
//! От чего зависит: deposit_page.rs, history.rs, num.rs, symbols.rs, ctx.rs, gateway/tx_hash.rs.
//! Настройки: через deposit_page.rs — venue.status_poll_ms [phemex]; через history.rs — venue.history_rows [phemex].
//! Решение 562 (Р13, запись 15.12.2026): сумма записи — amountRv (history::deposit); статусы записи — Success
//! (зачислен) и SecurityChecking (идёт проверка — Sent, не отказ); записи — новые первыми.
//!
//! Официально — Query deposit history records GET /phemex-deposit/wallets/api/depositHist (https://phemex-docs.github.io/
//! #query-deposit-history-records); Deposit status (#deposit-status): Success «Succeed deposit to Phemex account»,
//! Rejected, SecurityChecking, SecurityCheckFailed, AmlCsApporve, Confirmed «Deposit confirmed», New. Зачислено — только
//! Success; Confirmed — ещё нет (подтверждён в сети, проверки не пройдены). Статуса «зачислено, но выводить нельзя» (как
//! MEXC PRE_SUCCESS, решение 150) в документации нет — удержания вывода (withdraw_hold) у Phemex нет, пока живой депозит
//! не покажет обратное. Счёт зачисления — поле depositTo (SPOT / Contract) в таблице, в примере его нет (есть accountType:
//! 1) — показывается в журнале как пришло, перевод на спот — fund_move.rs по настройке.

use crate::core::types::{Asset, Transfer, TransferStatus};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::tx_hash;

use serde_json::Value;

use super::ctx::Ctx;
use super::history;
use super::num;
use super::symbols::Symbols;

/// Статус депозита по хешу транзакции (#query-deposit-history-records): общая страница монеты (deposit_page.rs) и
/// разбор (read). Ошибки: депозит не виден Phemex, отклонён, неизвестный статус; ошибки страницы — общие на интервал.
pub async fn deposit_status(
    ctx: &Ctx,
    symbols: &Symbols,
    asset: &Asset,
    tx: &str,
) -> GatewayResult<Transfer> {
    symbols.ensure_fresh(ctx).await?;
    let list = super::deposit_page::rows(ctx, &asset.ticker).await?;
    read(ctx, symbols, &list, tx)
}

/// Запись депозита по хешу в странице → перевод формата ядра (#query-deposit-history-records, #deposit-status).
/// Принимает: окружение, справочник (масштаб монеты), записи страницы, хеш. Ошибки: прежние — не виден
/// (DepositNotCredited), отклонён (DepositNotCredited), неизвестный статус и разбор записи (BadResponse с записью).
pub fn read(ctx: &Ctx, symbols: &Symbols, list: &[Value], tx: &str) -> GatewayResult<Transfer> {
    let rec = list
        .iter()
        .find(|r| num::text_opt(r, "txHash").is_some_and(|t| tx_hash::same(&t, tx)))
        .ok_or_else(|| {
            ctx.tag(GatewayError::new(
                ErrorCode::DepositNotCredited,
                None,
                format!("Депозит {tx} пока не виден Phemex"),
            ))
        })?;
    let status = match num::text(rec, "status")?.as_str() {
        "Success" => TransferStatus::Credited,
        "New" | "Confirmed" | "SecurityChecking" | "AmlCsApporve" => TransferStatus::Sent,
        s @ ("Rejected" | "SecurityCheckFailed") => {
            return Err(ctx.tag(
                GatewayError::new(
                    ErrorCode::DepositNotCredited,
                    None,
                    format!("Phemex: депозит {tx} не зачислен ({s})"),
                )
                .with_raw(rec.to_string()),
            ));
        }
        other => {
            return Err(super::errors::bad(
                &format!("неизвестный статус депозита {other}"),
                &rec.to_string(),
            ));
        }
    };
    history::deposit(ctx, symbols, rec, tx, status)
}
