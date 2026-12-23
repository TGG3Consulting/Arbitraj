//! Файл: venues/bsc_dex/send/cancel_cfg.rs
//! Что делает: настройки отмен площадки DEX (решение 585):
//! - optional — настройки settings::catalog::send::L1_UNUSED (send.max_wait_blocks, send.bundle_max_blocks,
//!   send.cancel_*) у dex.gas_mode = eip1559_l1 не обязательны: трекер без отмен и бандлов (send/track.rs →
//!   send/track_l1.rs при SendCfg.drop_wait) их не читает; у legacy (BSC), Base и Ethereum — как раньше;
//! - ladder_of / ladder_cfg — лестница цены отмены (решение 496, send/ladder.rs) из потолка send.exit_gas_cap_gwei,
//!   надбавки и числа отмен; перенесено из send/tx.rs без изменения поведения (предел размера); у eip1559_l1 — None.
//!
//! Кто вызывает: send/tx.rs (SendCfg::read; реэкспорт ladder_cfg), quote/gas.rs, connection_gas.rs.
//! От чего зависит: gateway/errors.rs, send/{gas_mode, ladder}.rs, num.rs, ctx.rs.
//! Настройки: send.exit_gas_cap_gwei, send.cancel_gas_bump_pct, send.cancel_max_attempts, dex.gas_mode [площадка DEX].

use rust_decimal::Decimal;

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::num;
use super::gas_mode::{self, GasMode};
use super::ladder::Ladder;

/// Что делает: не заданная настройка у eip1559_l1 — значение `unused` (трекер его не читает). Принимает: eip1559_l1 ли
/// площадка, результат чтения, значение «не используется». Возвращает: прочитанное или `unused`. Ошибки: прежние — у
/// других сетей и любая ошибка, кроме «не задана» (неверное значение — по-прежнему отказ).
pub fn optional<T>(l1: bool, read: GatewayResult<T>, unused: T) -> GatewayResult<T> {
    match read {
        Err(e) if l1 && e.code == ErrorCode::NotConfigured => Ok(unused),
        r => r,
    }
}

/// Что делает: лестница из потолка send.exit_gas_cap_gwei и уже прочитанных шага и числа ступеней. Принимает: окружение,
/// send.cancel_gas_bump_pct, send.cancel_max_attempts. Возвращает: None — потолок не задан или модель газа не legacy.
/// Ошибки: NotConfigured — dex.gas_mode не задана, потолок не переводится в wei; Internal хранилища.
pub(super) fn ladder_of(ctx: &Ctx, bump_pct: Decimal, steps: u64) -> GatewayResult<Option<Ladder>> {
    let cap = match ctx.dec("send.exit_gas_cap_gwei") {
        Ok(c) => c,
        Err(e) if e.code == ErrorCode::NotConfigured => return Ok(None),
        Err(e) => return Err(e),
    };
    if gas_mode::read(ctx)? != GasMode::Legacy {
        return Ok(None);
    }
    let cap_wei = num::to_units(cap * Decimal::from(1_000_000_000u64), 0).ok_or_else(|| {
        ctx.not_set(
            "send.exit_gas_cap_gwei",
            "send.exit_gas_cap_gwei не переводится в wei",
        )
    })?;
    Ok(Some(Ladder {
        cap_wei,
        bump_pct,
        steps,
    }))
}

/// Что делает: лестница для пути без SendCfg (котировка продажи выхода, «Газ сети») — те же настройки, прочитанные
/// сейчас. Принимает: окружение. Возвращает: None — потолок не задан или модель газа не legacy.
/// Ошибки: NotConfigured — потолок задан, а send.cancel_gas_bump_pct или send.cancel_max_attempts нет.
pub fn ladder_cfg(ctx: &Ctx) -> GatewayResult<Option<Ladder>> {
    // Решение 585: у eip1559_l1 отмен и лестницы нет — надбавка и число отмен (L1_UNUSED) не читаются.
    if matches!(ctx.dec("send.exit_gas_cap_gwei"), Err(e) if e.code == ErrorCode::NotConfigured)
        || matches!(gas_mode::read(ctx), Ok(GasMode::Eip1559L1))
    {
        return Ok(None);
    }
    ladder_of(
        ctx,
        ctx.dec("send.cancel_gas_bump_pct")?,
        ctx.int("send.cancel_max_attempts")?,
    )
}

#[cfg(test)]
#[path = "l1_readers_tests.rs"]
mod tests;
