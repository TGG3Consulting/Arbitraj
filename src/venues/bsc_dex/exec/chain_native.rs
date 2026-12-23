//! Файл: venues/bsc_dex/exec/chain_native.rs
//! Что делает: решение 584 (A1) — команды Universal Router шага пути с учётом нативного Uniswap V4: обычный шаг — ровно
//! прежняя одна команда exec/chain.rs routed_command (байт в байт, И1: calldata всех прежних путей не меняется); шаг по
//! нативному пулу (pools/v4_native.rs is_native) — через ворота UR (pools/v4_native_gate.rs: S и G_rec; код роутера
//! прочитан фоном — exec/native_warm.rs, здесь запросов к узлу нет) и команды exec/swap_v4_native.rs (несколько команд: Permit2 / UNWRAP /
//! V4_SWAP / WRAP). Признака «проба» нет: проба и сделка проходят одни ворота (exec/plan.rs build — общий для обеих).
//! Решение 62 (refuse_62): монета сделки — нативная, а на пути нативный пул — отказ всегда, явно.
//! Кто вызывает: exec/plan.rs (build), exec/universal.rs, exec/bundle.rs — вместо chain::routed_command (push → extend);
//! exec/native.rs (adapt — refuse_62).
//! От чего зависит: exec/{chain, swap_v4_native, ur}.rs, pools/{v4_native, v4_native_gate, v4_native_ur}.rs, ctx.rs.
//! Настройки: dex.v4_native_exec [DEX пула] (через ворота).

use alloy_primitives::{Address, Bytes};

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::pools::v4_native::is_native;
use super::super::pools::v4_native_gate::{self, Gate};
use super::super::pools::v4_native_ur;
use super::chain::{self, Step};
use super::ur::Format;

/// Что делает: команды шага. Принимает: окружение, шаг, формат UR, кошелёк, (роутер, Permit2). Возвращает: команды по
/// порядку (обычный шаг — одна). Ошибки: как chain::routed_command; NoRoute — нативный пул без ворот UR (S = нет —
/// прежний текст v4_native::refusal) или команды не строятся (exec/swap_v4_native.rs).
pub async fn commands(
    ctx: &Ctx,
    s: &Step,
    f: Format,
    wallet: Address,
    target: (Address, Address),
) -> GatewayResult<Vec<(u8, Bytes)>> {
    if !is_native(&s.entry) {
        return Ok(vec![chain::routed_command(ctx, s, f, wallet, target).await?]);
    }
    if !(v4_native_gate::switched(ctx, &s.entry) && v4_native_ur::rec(ctx, &s.entry)) {
        return Err(ctx.err(ErrorCode::NoRoute, v4_native_gate::refusal(ctx, &s.entry, Gate::Ur)));
    }
    super::swap_v4_native::commands(ctx, &s.entry, f, &s.order, (s.from_wallet, s.to_wallet), wallet)
}

/// Что делает: решение 62 — монета сделки нативная (обёртка на краю доли) и на пути нативный пул V4 — отказ всегда.
/// Принимает: окружение, доли. Ошибки: NoRoute с причиной «решение 62».
pub fn refuse_62(ctx: &Ctx, legs: &[Vec<Step>]) -> GatewayResult<()> {
    match legs.iter().flatten().find(|s| is_native(&s.entry)) {
        Some(s) => Err(ctx.err(
            ErrorCode::NoRoute,
            format!(
                "решение 62: монета сделки — нативная {}, а на пути пул {} с нативной монетой ({} {:?}) — сделки \
                 нет (решение 584, И6)",
                super::super::place_label::native(ctx),
                super::super::pools::v4_native::label(&s.entry),
                s.entry.family.id,
                s.entry.pool.reference
            ),
        )),
        None => Ok(()),
    }
}
