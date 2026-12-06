//! Файл: venues/bsc_dex/send/gas_feed.rs
//! Что делает: решение 497 (Q3, spec-Q §2.6, E2) — «нет монеты газа на отмену» и продолжение по её поступлению.
//! Трекер (send/track_step.rs) не смог подписать первую отмену (InsufficientBalance, подписанной ещё нет) — shortage
//! считает нехватку (нужно = цена ступени × лимит газа отмены из eth_estimateGas, есть = eth_getBalance) и make даёт
//! «подающего» — замыкание над копией Watch (ключ, chainId, каналы отмены, настройки — всё прочитано до отправки
//! исходной, решение 398). Нехватка и подающий кладутся в память застревания кошелька (wallet/queue_stall.rs);
//! остановленная очередь (wallet/auto_release.rs) раз в send.max_wait_blocks зовёт подающего: монеты хватает — отмена
//! по наименьшей цене замены (ladder::need_of от наибольшей подписанной цены) подписывается, её хеш записывается в
//! SQLite и журнал отмен до подачи (cancel::post), подаётся во все каналы отмены, и дальше её подаёт обычная подача из
//! остановленной очереди (Resend). Не хватает — None, следующий срок. Только BSC (Watch::fast).
//! Кто вызывает: send/track_step.rs (shortage, make), wallet/auto_release.rs (через queue_stall::Feed).
//! От чего зависит: send/cancel.rs (sign, post), send/ladder.rs, send/tx.rs (limit_by), wallet/balances.rs, num.rs.
//! Настройки: нет (всё — из SendCfg Watch).

use std::sync::Arc;

use alloy_primitives::{Bytes, U256};

use crate::core::types::{AttemptKind, GasShort};
use crate::gateway::errors::ErrorCode;

use super::super::num;
use super::super::wallet::balances;
use super::super::wallet::queue_stall::Feed;
use super::track_util::{Resend, Watch};
use super::tx_price::TxPrice;

/// Что делает: нехватка монеты газа на отмену по цене price. Принимает: что отслеживается, цену (wei). Возвращает:
/// GasShort; None — оценка газа или баланс не прочитаны (нехватка тогда не показывается). Ошибок нет.
pub async fn shortage(w: &Watch, price: U256) -> Option<GasShort> {
    let gas = super::tx::limit_by(
        &w.ctx,
        w.cfg.gas_margin_pct,
        w.from,
        w.from,
        &Bytes::new(),
        U256::ZERO,
    )
    .await
    .ok()?;
    let have = balances::bnb(&w.ctx, w.from).await.ok()?;
    Some(GasShort {
        have_wei: num::to_units(have, num::BNB_DECIMALS)?,
        need_wei: price.saturating_mul(U256::from(gas)),
        nonce: w.nonce,
        for_attempt: AttemptKind::Cancel,
    })
}

/// Что делает: подающий отмену после поступления монеты газа (см. шапку). Принимает: что отслеживается (копируется),
/// наибольшую подписанную цену nonce (wei). Возвращает: Feed. Ошибок нет.
pub fn make(w: &Watch, top: U256) -> Feed {
    let w = Arc::new(w.clone());
    let every = w.cfg.max_wait;
    let run = Arc::new(move |head: u64| {
        let w = w.clone();
        Box::pin(async move { try_cancel(&w, top, head).await })
            as super::super::wallet::queue_stall::FeedFut
    });
    Feed { every, run }
}

/// Одна попытка: подписать и подать отмену; монеты не хватает или сбой — None. Ошибок нет: сбои — в журнал.
async fn try_cancel(w: &Watch, top: U256, head: u64) -> Option<Resend> {
    let need = super::ladder::need_of(top, w.cfg.bump_pct, super::gas_floor(&w.cancel_ready))?;
    let tx = match super::cancel::sign(w, TxPrice::Legacy(need), head).await {
        Ok(t) => t,
        Err(e) if e.code == ErrorCode::InsufficientBalance => {
            // Доделка шага 9: пришло меньше нужного — новые цифры нехватки (событие шлёт auto_release, ядро —
            // повторный gas.buy_needed).
            if let Some(g) = shortage(w, need).await {
                super::super::wallet::queue_stall::update_short(w.queue.stall(), g);
            }
            return None;
        }
        Err(e) => {
            let msg = format!(
                "отмена nonce {} после пополнения не подписана: {}",
                w.nonce, e.message
            );
            w.ctx
                .log(
                    crate::storage::journal::Level::Warn,
                    "send.queue_halted",
                    msg,
                    None,
                )
                .await;
            return None;
        }
    };
    w.cancels
        .lock()
        .unwrap_or_else(|p| p.into_inner())
        .push(tx.hash);
    if let Err(e) = super::cancel::post(w, &tx, head).await
        && matches!(e.code, ErrorCode::Internal | ErrorCode::OutcomeUnknown)
    {
        // Хеш не записан в SQLite — отмена не подана; следующий срок.
        return None;
    }
    // Нехватка снята, поданная отмена — последняя попытка застревания (событие шлёт auto_release).
    super::super::wallet::queue_stall::funded(w.queue.stall(), tx.hash, need, head);
    let msg = format!(
        "монета газа пришла — отмена {} (nonce {}, {need} wei) подписана и подана",
        tx.hash, w.nonce
    );
    w.ctx
        .log(
            crate::storage::journal::Level::Warn,
            "send.tx_not_included",
            msg,
            None,
        )
        .await;
    Some(Resend {
        hash: tx.hash,
        raw: tx.raw,
        ready: w.cancel_ready.clone(),
        bundle_max: w.cfg.bundle_max,
        every: w.cfg.max_wait,
    })
}
