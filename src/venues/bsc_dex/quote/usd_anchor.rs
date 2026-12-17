//! Файл: venues/bsc_dex/quote/usd_anchor.rs
//! Что делает: решение 565 (Т2 — «USD-монета сети», этап 5 DEX ↔ DEX, 4.2 проекта) — одно место «якорь»: токен
//! USD-монеты сети, в которой считаются пороги и учёт циклов вселенной (только пересчёт по пулам, без обмена). Якорь —
//! расчётная монета площадки (Tokens::usdt окружения котировки: в экземпляре с биржами — USDT/USDC сети по
//! venue.quote_asset и закреплённому контракту, решения 430, 530; без бирж — dex.settlement_contract, этап 2б
//! tokens_universe.rs anchor). Новая настройка не вводится (К22). Профиль физической расчётной монеты
//! dex_dex.bridged_usdt — прежний механизм решения cycle_cash (cycle_cost.rs rates для этой базы), не якорь.
//! Нет якоря — NotConfigured с причиной (4.1.5: циклы — сигналы с причиной, без паники и пустого графа).
//! Кто вызывает: quote/cycle_scan_uni.rs, quote/cycle_cost.rs (окружение вселенной).
//! От чего зависит: tokens.rs, quote/mod.rs (Quoting).
//! Настройки: через Tokens::usdt — venue.quote_asset, dex.settlement_contract [bsc_dex].

use alloy_primitives::Address;

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::Quoting;

/// Якорь: токен и его decimals.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Anchor {
    pub token: Address,
    pub dec: u8,
}

/// Что делает: якорь окружения (см. шапку). Ошибки: NotConfigured — якорь не задан; узел (decimals).
pub async fn of(q: &Quoting) -> GatewayResult<Anchor> {
    let ctx = &q.ctx;
    let token = q.tokens.usdt(ctx).map_err(|e| {
        ctx.err(
            ErrorCode::NotConfigured,
            format!("не задан якорь USD-монеты сети (venue.quote_asset и её контракт): {}", e.message),
        )
    })?;
    let dec = q.tokens.decimals(ctx, token).await?;
    Ok(Anchor { token, dec })
}
