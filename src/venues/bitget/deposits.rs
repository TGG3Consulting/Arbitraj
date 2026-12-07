//! Файл: venues/bitget/deposits.rs
//! Что делает: статус депозита Bitget по хешу транзакции: записи депозитов монеты в окне venue.history_window_s
//! (records.rs), сравнение tradeId с хешем (gateway::tx_hash::same).
//! Кто вызывает: mod.rs (deposit_status).
//! От чего зависит: records.rs, num.rs, ctx.rs, gateway/tx_hash.rs.
//! Настройки: через records.rs — venue.history_window_s [bitget].
//!
//! Официально — Get Deposit Records GET /api/v2/spot/wallet/deposit-records
//! https://www.bitget.com/docs/catalog/classic-spot-account/classic-spot-account#get-deposit-records: поиска по хешу нет
//! (параметры coin, orderId, startTime*, endTime*, idLessThan, limit ≤ 100) — ищется по страницам окна: следующая
//! страница — idLessThan = orderId последней записи (старее), пока страница полная (аудит круга Base 29.11.2026: раньше
//! смотрелась только первая сотня записей окна). status: «pending: pending confirmation», «fail», «success» (в таблице поле названо
//! «Withdrawal status» — небрежность документации). Статуса «предварительно зачислено» (как MEXC PRE_SUCCESS, решение
//! 150) в документации нет — удержания вывода (withdraw_hold) у Bitget нет, пока живой депозит не покажет обратное.

use crate::core::types::{Asset, Transfer, TransferStatus};
use crate::gateway::errors::{ErrorCode, GatewayError, GatewayResult};
use crate::gateway::tx_hash;

use super::ctx::Ctx;
use super::num;
use super::records::{self, LIMIT_MAX};

/// Статус депозита по хешу транзакции. Ошибки: депозит не виден Bitget, не зачислен (fail), неизвестный статус.
pub async fn deposit_status(ctx: &Ctx, asset: &Asset, tx: &str) -> GatewayResult<Transfer> {
    let rec = find(ctx, asset, tx).await?.ok_or_else(|| {
        ctx.tag(GatewayError::new(
            ErrorCode::DepositNotCredited,
            None,
            format!("Депозит {tx} пока не виден Bitget"),
        ))
    })?;
    let rec = &rec;
    let status = match num::text(rec, "status")?.as_str() {
        "success" => TransferStatus::Credited,
        "pending" => TransferStatus::Sent,
        "fail" => {
            return Err(ctx.tag(
                GatewayError::new(
                    ErrorCode::DepositNotCredited,
                    None,
                    format!("Bitget: депозит {tx} не зачислен (fail)"),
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
    records::transfer(ctx, rec, tx, status)
}

/// Что делает: запись депозита монеты по хешу — все страницы окна (idLessThan = orderId последней записи страницы).
/// Принимает: монету, хеш. Возвращает: Some(запись) или None — в окне нет. Ошибки: связь, ключи, коды Bitget;
/// BadResponse — у полной страницы нет orderId последней записи или курсор повторился (листать дальше нечем).
async fn find(ctx: &Ctx, asset: &Asset, tx: &str) -> GatewayResult<Option<serde_json::Value>> {
    let limit: usize = LIMIT_MAX.parse().unwrap_or(usize::MAX);
    let mut before: Option<String> = None;
    let mut seen = std::collections::HashSet::new();
    loop {
        let mut q = vec![
            ("coin", asset.ticker.clone()),
            ("limit", LIMIT_MAX.to_string()),
        ];
        if let Some(id) = &before {
            q.push(("idLessThan", id.clone()));
        }
        let list = records::fetch(ctx, "/api/v2/spot/wallet/deposit-records", q).await?;
        if let Some(r) = list
            .iter()
            .find(|r| records::hash(r).is_some_and(|t| tx_hash::same(&t, tx)))
        {
            return Ok(Some(r.clone()));
        }
        if list.len() < limit {
            return Ok(None);
        }
        let last = list.last().and_then(|r| num::text_opt(r, "orderId"));
        let Some(last) = last.filter(|id| seen.insert(id.clone())) else {
            return Err(super::errors::bad(
                "deposit-records: нечем листать (нет orderId последней записи или повтор)",
                "",
            ));
        };
        before = Some(last);
    }
}
