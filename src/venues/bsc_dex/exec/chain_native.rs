//! Файл: venues/bsc_dex/exec/chain_native.rs
//! Что делает: решение 584 (A1) — команды Universal Router шага пути с учётом нативного Uniswap V4: обычный шаг — ровно
//! прежняя одна команда exec/chain.rs routed_command (байт в байт, И1: calldata всех прежних путей не меняется); шаг по
//! нативному пулу (pools/v4_native.rs is_native) — через ворота UR (pools/v4_native_gate.rs: S и G_rec; код роутера
//! прочитан фоном — exec/native_warm.rs, здесь запросов к узлу нет) и команды exec/swap_v4_native.rs (несколько команд: Permit2 / UNWRAP /
//! V4_SWAP / WRAP). Признака «проба» нет: проба и сделка проходят одни ворота (exec/plan.rs build — общий для обеих).
//! Решение 617 (join): соседние нативные шаги одного роутера идут без оборота — WRAP_ETH(роутер, всё) → UNWRAP_WETH(роутер, 0)
//! между двумя V4_SWAP убираются: TAKE(0x0, роутер) первого → SETTLE(0x0, весь баланс) второго. Записи пяти роутеров
//! (tests/data/v4_native_ur_glue_*_2026-12-24): выход тот же, газ меньше на 27–40 тыс.; прочие команды — байт в байт.
//! Решение 62 (refuse_62): монета сделки — нативная, а на пути нативный пул — отказ всегда, явно.
//! Кто вызывает: exec/plan.rs (build), exec/universal.rs, exec/bundle.rs — вместо chain::routed_command (join);
//! exec/native.rs (adapt — refuse_62).
//! От чего зависит: exec/{chain, swap_v4_native, ur}.rs, pools/{v4_native, v4_native_gate, v4_native_ur}.rs, ctx.rs.
//! Настройки: dex.v4_native_exec [DEX пула] (через ворота).

use alloy_primitives::{Address, Bytes, U256};

use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::pools::v4_native::is_native;
use super::super::pools::v4_native_gate::{self, Gate};
use super::super::pools::v4_native_ur;
use super::chain::{self, Step};
use super::ur::{self, Format};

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

/// Что делает: команды следующего шага — к плану (решение 617, см. шапку). Принимает: команды плана, команды шага. Пара
/// «оборот на роутер, разворот всего» бывает только на стыке двух нативных шагов (exec/swap_v4_native.rs). Ошибок нет.
pub fn join(plan: &mut Vec<(u8, Bytes)>, mut step: Vec<(u8, Bytes)>) {
    let wrap = plan
        .last()
        .is_some_and(|(c, i)| *c == ur::WRAP_ETH && *i == ur::native(ur::ADDRESS_THIS, ur::CONTRACT_BALANCE));
    let unwrap = step
        .first()
        .is_some_and(|(c, i)| *c == ur::UNWRAP_WETH && *i == ur::native(ur::ADDRESS_THIS, U256::ZERO));
    if wrap && unwrap {
        plan.pop();
        step.remove(0);
    }
    plan.extend(step);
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
