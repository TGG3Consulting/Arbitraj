//! Файл: venues/bsc_dex/exec/executor/pool_gate_native.rs
//! Что делает: решение 584 (Б) и дополнение И — шаг пула с нативной currency0 (pools/v4_native.rs is_native) исполнителем
//! кошелька окружения: форма шага (Uniswap V4 — UNI_V4, пул шага PoolManager; Infinity CL / Bin — INF_CL / INF_BIN, пул
//! шага Vault dex.vault), допуск (S этой DEX, версия v7, без крючка) и класс «нативный без крючка» (live_class.rs
//! Hook::Native: 19N / 20N / 21N) записи v7 сети. Правило допуска и факт пробы — pool_gate.rs (decide / admits).
//! Кто вызывает: exec/executor/{entry, pool_gate}.rs.
//! От чего зависит: exec/executor/{pool_gate, live_proof, kind_key, code}.rs, pools/{registry, key, exec_kind, v4_native,
//! v4_native_gate}.rs, ctx.rs.
//! Настройки: dex.vault [DEX Infinity] — адрес шага (как entry.rs singleton_step); dex.v4_native_exec — через v4_native_gate.

use alloy_primitives::Address;

use crate::core::types::PoolRef;

use super::super::super::ctx::Ctx;
use super::super::super::pools::exec_kind::ExecKind;
use super::super::super::pools::key::PoolKey;
use super::super::super::pools::registry::Entry;
use super::super::super::pools::v4_native::is_native;
use super::super::super::pools::v4_native_gate::switched;
use super::code::Version;
use super::live_class::{Class, Hook};
use super::pool_gate::{admits, admitted};

/// Что делает: решение 584 — шаг нативного пула исполнителем окружения (entry.rs fits вместо shape): Uniswap V4 — UNI_V4,
/// пул шага — PoolManager ссылки; дополнение И — Infinity CL / Bin — INF_CL / INF_BIN, пул шага — Vault (dex.vault, как
/// entry.rs singleton_step: его же исключает выбор кредитора займа, quote/flash_pick.rs — повторный lock того же Vault
/// откатится LockerAlreadySet). Токены пары — обёртка и currency1; допуск — decide. Принимает: окружение, нативный пул.
/// Возвращает: вид и адрес пула шага или причину. Ошибок иных нет.
pub fn native_step(ctx: &Ctx, e: &Entry) -> Result<(ExecKind, Address), String> {
    let (k, manager) = native_shape(e).ok_or_else(|| format!("{}: нативный пул — не шаг менеджера (UNI_V4 / INF_*)", e.family.id))?;
    admits(ctx, e, k, Address::ZERO).map_err(|w| format!("{}: {w}", e.family.id))?;
    if k == ExecKind::UniV4 {
        return Ok((k, manager));
    }
    let vault = ctx.dex_addr("dex.vault", e.family.id).map_err(|w| format!("{}: {}", e.family.id, w.message))?;
    Ok((k, vault))
}

/// Что делает: native_step без строк (горячий путь entry.rs fits_ok). Ошибок нет.
pub fn native_step_ok(ctx: &Ctx, e: &Entry) -> bool {
    native_shape(e).is_some_and(|(k, _)| admitted(ctx, e, k, Address::ZERO))
}

/// Форма нативного шага: вид UNI_V4 (ключ Uniswap) или INF_CL / INF_BIN (ключ Infinity, менеджер ключа = менеджер
/// ссылки), ссылка — пул менеджера, ключ без крючка, токены пары — пара ключа. Ошибок нет.
fn native_shape(e: &Entry) -> Option<(ExecKind, Address)> {
    let k = e.family.executor_kind?;
    let PoolRef::Singleton { manager, id } = &e.pool.reference else {
        return None;
    };
    let key = e.key.as_ref()?;
    let (c0, c1, hooks) = match (k, key) {
        (ExecKind::UniV4, PoolKey::Uniswap(d)) => (d.currency0, d.currency1, d.hooks),
        (ExecKind::InfCl | ExecKind::InfBin, PoolKey::Infinity(d)) if d.manager == *manager => (d.currency0, d.currency1, d.hooks),
        _ => return None,
    };
    let ok = is_native(e)
        && key.id() == *id
        && hooks == Address::ZERO
        && super::kind_key::check_tokens_v7((c0, c1), e.pool.token0, e.pool.token1).is_ok();
    ok.then_some((k, *manager))
}

/// Решение 584: нативный пул допустим к исполнителю — S, версия v7, без крючка; Д4 — код v7 уже сверён фоном
/// (exec/native_warm.rs), иначе первая сделка ждала бы узел. Ошибок нет.
pub(super) fn native_ok(ctx: &Ctx, e: &Entry, ver: Version, hooks: Address) -> bool {
    ver == Version::V7 && hooks == Address::ZERO && switched(ctx, e) && super::onchain::ready_v7(ctx)
}

/// Решение 584: горячий путь — класс «нативный без крючка» вида шага принят записью пары (без строк). Ошибок нет.
pub(super) fn native_accepted(ver: Version, chain: Option<u64>, k: ExecKind) -> bool {
    let Some(kind) = super::live_proof::number(k) else {
        return false;
    };
    let c = Class { kind, hook: Hook::Native };
    super::live_proof::verdicts_of(ver, chain).as_ref().is_ok_and(|l| l.iter().any(|x| x.class == c && x.accepted))
}

/// Решение 584: класс «нативный без крючка» вида шага принят записью пары (версия, сеть). Ошибки (текст): не принят.
pub(super) fn native_class(ver: Version, chain: Option<u64>, k: ExecKind) -> Result<(), String> {
    let kind = super::live_proof::number(k).ok_or("не шаг менеджера")?;
    let c = Class { kind, hook: Hook::Native };
    super::live_proof::admits_in(ver, chain, super::live_proof::verdicts_of(ver, chain), c)
}
