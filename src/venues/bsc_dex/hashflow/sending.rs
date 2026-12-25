//! Файл: venues/bsc_dex/hashflow/sending.rs
//! Что делает: решение 670 — какую подписанную котировку отправляют сейчас: по этому exec/txs.rs узнаёт обмен и в Ethereum отдаёт его
//! строителям, а закрытая отправка — сделку, монету и сторону. marker — прежняя запись «чем найти» для пути с каналами.
//! Кто вызывает: exec/txs.rs, closed/signed.rs. От чего зависит: dispatch.rs (DISPATCH, marker_as). Настройки: нет.

use alloy_primitives::{B256, U256};

use super::super::{ctx::Ctx, exec::swap_ctx::SwapCtx, send::ready::Ready};
use super::dispatch::{DISPATCH, marker_as};
use crate::core::types::TradeRequest;
use crate::gateway::{errors::GatewayResult, pending::PendingRef};

/// Подписанная котировка, которую сейчас отправляют: поручение и контекст разбора. None — отправляют не её. Ошибок нет.
pub(in crate::venues::bsc_dex) fn current() -> Option<(TradeRequest, SwapCtx)> {
    DISPATCH.try_with(|d| (d.req.clone(), d.parse.clone())).ok()
}

/// Отправляют ли сейчас подписанную котировку. Ошибок нет.
pub(in crate::venues::bsc_dex) fn sending() -> bool {
    DISPATCH.try_with(|_| ()).is_ok()
}

/// marker_as для каналов `ready`. Ошибки: как у marker_as.
pub(in crate::venues::bsc_dex) fn marker(
    ctx: &Ctx,
    hash: B256,
    nonce: u64,
    ready: &[Ready],
    need: U256,
    fee_only: U256,
) -> GatewayResult<Option<PendingRef>> {
    marker_as(ctx, hash, nonce, Some(ready), need, fee_only)
}
