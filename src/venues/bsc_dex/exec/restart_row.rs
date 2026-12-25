//! Файл: venues/bsc_dex/exec/restart_row.rs
//! Что делает: решение 497 (S1, spec-Q §2.20 п. 1; W2) — до отправки любой транзакции кошелька в строку попыток nonce
//! (wallet/queue_store.rs, писатель кошелька без ожидания коммита — Р16) пишутся: блок отправки (first_block —
//! нижняя граница поиска по телам блоков, wallet/nonce_find.rs), id сделки, запрос сделки (TradeRequest) и «чем
//! найти» (PendingRef: хеш, nonce и контекст разбора свопа SwapCtx) — чтобы после перезапуска ядро выяснило исход
//! само (Venue::pending_for → core/restart_resolve.rs). Запрос и контекст — task-local свопа (scope в
//! exec/swap_send.rs send_swap); вне свопа (approve, вывод, служебные) пишутся только блок и хеш.
//! Чтение той же строки для выяснения — pending (Venue::pending_for через ext_source/trade.rs).
//! Кто вызывает: exec/swap_send.rs (scope), exec/txs.rs (write), ext_source/trade.rs (pending).
//! От чего зависит: exec/swap_ctx.rs, wallet/queue_store.rs, gateway/pending.rs.
//! Настройки: нет.

use std::future::Future;

use alloy_primitives::B256;

use crate::core::types::TradeRequest;
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::gateway::pending::PendingRef;

use super::super::ctx::Ctx;
use super::swap_ctx::SwapCtx;

tokio::task_local! {
    /// Запрос и контекст разбора свопа, который сейчас отправляется.
    static ROW: (TradeRequest, SwapCtx);
}

/// Что делает: выполняет отправку свопа с запросом и контекстом для строки попыток. Ошибок нет.
pub async fn scope<F: Future>(req: TradeRequest, sc: SwapCtx, fut: F) -> F::Output {
    ROW.scope((req, sc), fut).await
}

/// Контекст разбора свопа, который сейчас отправляется. None — отправляется не своп. Ошибок нет.
pub fn context() -> Option<SwapCtx> {
    ROW.try_with(|(_, sc)| sc.clone()).ok()
}

/// Что делает: записать в строку попыток nonce данные для выяснения после перезапуска (см. шапку). Принимает:
/// окружение, ключ очереди, nonce, хеш, блок отправки. Ошибок нет (итог записи — wallet/persist.rs).
pub fn write(ctx: &Ctx, key: &str, nonce: u64, hash: B256, block: u64) {
    let (deal, req, pend) = match ROW.try_with(|(r, sc)| (r.clone(), sc.clone())) {
        Ok((r, sc)) => {
            let pend = PendingRef {
                venue_ref: Some(hash.to_string()),
                nonce: Some(nonce),
                parse: serde_json::to_value(&sc).ok(),
                ..PendingRef::default()
            };
            (Some(r.deal_id.clone()), serde_json::to_string(&r).ok(), serde_json::to_string(&pend).ok())
        }
        Err(_) => (None, None, None),
    };
    super::super::wallet::queue_store::intent_at(ctx, key, (nonce, hash, block), (deal, req, pend));
}

/// Что делает: запрос и «чем найти» сделки из строки попыток кошелька — с хешами отмен, замещений и прежних операций
/// nonce. Строку заняла другая операция — последняя невошедшая закрытая продажа сделки (670). Возвращает: None — ничего этого нет.
/// Ошибки: Internal — строка не прочитана.
pub async fn pending(ctx: &Ctx, deal: &str) -> GatewayResult<Option<(TradeRequest, PendingRef)>> {
    let row = super::super::wallet::queue_store::cancels_load(ctx)
        .await
        .map_err(|e| ctx.err(ErrorCode::Internal, e))?;
    let Some(r) = row else {
        return Ok(None);
    };
    if r.deal.as_deref() != Some(deal) {
        return Ok(r.missed.iter().rev().filter(|m| m.deal == deal).find_map(|m| m.sale()));
    }
    let (Some(req), Some(pend)) = (r.req.as_deref(), r.pend.as_deref()) else {
        return Ok(None);
    };
    let (Ok(req), Ok(pend)) = (serde_json::from_str::<TradeRequest>(req), serde_json::from_str(pend)) else {
        return Ok(None);
    };
    Ok(Some((req, super::swap_ctx::with_cancels(pend, &r.cancels))))
}
