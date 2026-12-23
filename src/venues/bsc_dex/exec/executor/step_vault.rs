//! Файл: venues/bsc_dex/exec/executor/step_vault.rs
//! Что делает: решение 579, этап 4 (v7-1 критики) — хранилище шага: у Balancer V2 / V3 и PancakeSwap Infinity (CL, Bin,
//! Stable) шаг исполнителя зовёт не пул и не менеджер пулов, а общее хранилище семейства — dex.vault этой DEX. Один
//! источник адреса (of) — у сборки шага (entry.rs, pool_gate_native.rs) и у выбора кредитора займа (quote/flash_pick.rs
//! busy — через relock): кредитор-хранилище, внутри займа которого шаг снова зовёт его же, откатил бы пробу.
//!
//! Кого исключает relock — по записям tests/data/flash_busy_2026-12-23 (кредитор = хранилище шага, свой исполнитель):
//! - Balancer V2 — `BAL#400` (nonReentrant), Infinity CL и Bin — `LockerAlreadySet(address)`: исключаются; Infinity
//!   Stable — тот же Vault.lock (пул в крючке пула CL, шаг INF_CL);
//! - Balancer V3 — НЕ исключается: вложенный unlock у Vault V3 разрешён, круг прошёл с тем же итогом, что у прочих.
//!
//! Кто вызывает: exec/executor/{entry, pool_gate_native}.rs, quote/flash_pick.rs.
//! От чего зависит: ctx.rs (dex_addr), pools/registry.rs (Entry), pools/exec_kind.rs.
//! Настройки: dex.vault [DEX] (только чтение настройки, узел не спрашивается).

use alloy_primitives::Address;

use super::super::super::ctx::Ctx;
use super::super::super::pools::exec_kind::ExecKind;
use super::super::super::pools::registry::Entry;
use crate::gateway::errors::GatewayResult;

/// Что делает: хранилище семейства пула. Принимает: окружение, пул. Возвращает: адрес dex.vault. Ошибки: NotConfigured —
/// dex.vault этой DEX не задана.
pub fn of(ctx: &Ctx, e: &Entry) -> GatewayResult<Address> {
    ctx.dex_addr("dex.vault", e.family.id)
}

/// Что делает: хранилище, которое шаг пула зовёт и которое не пускает второй раз внутри своего же займа (см. шапку).
/// Принимает: окружение, пул. Возвращает: адрес; None — у шага такого хранилища нет или dex.vault не задана (тогда нет и
/// самого шага). Ошибок нет.
pub fn relock(ctx: &Ctx, e: &Entry) -> Option<Address> {
    match e.family.executor_kind? {
        ExecKind::Balancer | ExecKind::InfCl | ExecKind::InfBin => of(ctx, e).ok(),
        _ => None,
    }
}
