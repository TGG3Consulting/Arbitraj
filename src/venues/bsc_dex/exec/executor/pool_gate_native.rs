//! Файл: venues/bsc_dex/exec/executor/pool_gate_native.rs
//! Что делает: решение 584 (Б) и дополнение И — шаг пула с нативной currency0 (pools/v4_native.rs is_native) исполнителем
//! кошелька окружения: форма шага (Uniswap V4 — UNI_V4, пул шага PoolManager; Infinity CL / Bin — INF_CL / INF_BIN, пул
//! шага Vault dex.vault), допуск (S этой DEX, версия v7) и класс «нативный без крючка» (live_class.rs Hook::Native: 19N /
//! 20N / 21N) записи v7 сети. Правило допуска и факт пробы — pool_gate.rs (decide / admits). Решение 617: нативный пул с
//! крючком — как ERC-20 с крючком: класс записью не принимается никогда, пул открывает только его проба (pool_pass.rs).
//! Кто вызывает: exec/executor/{entry, pool_gate, pass_view}.rs, check/{pass_cycle, pass_pool}.rs.
//! От чего зависит: exec/executor/{pool_gate, live_proof, kind_key, code}.rs, pools/{registry, key, exec_kind, v4_native,
//! v4_native_gate}.rs, ctx.rs.
//! Настройки: dex.vault [DEX Infinity] — адрес шага (как entry.rs singleton_step); dex.v4_native_exec — через v4_native_gate.

use alloy_primitives::Address;

use crate::core::types::PoolRef;

use super::super::super::ctx::Ctx;
use super::super::super::pools::exec_kind::ExecKind;
use super::super::super::pools::families::Proto;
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
    let (k, manager, hooks) =
        native_shape(e).ok_or_else(|| format!("{}: нативный пул — не шаг менеджера (UNI_V4 / INF_*)", e.family.id))?;
    admits(ctx, e, k, hooks).map_err(|w| format!("{}: {w}", e.family.id))?;
    if k == ExecKind::UniV4 {
        return Ok((k, manager));
    }
    let vault = super::step_vault::of(ctx, e).map_err(|w| format!("{}: {}", e.family.id, w.message))?;
    Ok((k, vault))
}

/// Что делает: native_step без строк (горячий путь entry.rs fits_ok). Ошибок нет.
pub fn native_step_ok(ctx: &Ctx, e: &Entry) -> bool {
    native_shape(e).is_some_and(|(k, _, hooks)| admitted(ctx, e, k, hooks))
}

/// Форма нативного шага: вид UNI_V4 (ключ Uniswap) или INF_CL / INF_BIN (ключ Infinity, менеджер ключа = менеджер
/// ссылки), ссылка — пул менеджера, токены пары — пара ключа. Возвращает: вид, менеджер, крючок ключа. Ошибок нет.
fn native_shape(e: &Entry) -> Option<(ExecKind, Address, Address)> {
    let k = e.family.executor_kind?;
    let PoolRef::Singleton { manager, id } = &e.pool.reference else {
        return None;
    };
    let key = e.key.as_ref()?;
    let (c0, c1) = match (k, key) {
        (ExecKind::UniV4, PoolKey::Uniswap(d)) => (d.currency0, d.currency1),
        (ExecKind::InfCl | ExecKind::InfBin, PoolKey::Infinity(d)) if d.manager == *manager => (d.currency0, d.currency1),
        _ => return None,
    };
    let ok = is_native(e)
        && key.id() == *id
        && super::kind_key::check_tokens_v7((c0, c1), e.pool.token0, e.pool.token1).is_ok();
    ok.then_some((k, *manager, key.hooks()))
}

/// Решение 617: форма шага для пробы через исполнитель (check/{pass_cycle, pass_pool}.rs — берут только шаг менеджера) и
/// карточки (pass_view.rs): вид и крючок ключа. Нативный пул — только при S (без S его никто не пробует, как раньше),
/// прочий — entry.rs shape. None — шаг не строится. Ошибок нет.
pub fn probe_form(ctx: &Ctx, e: &Entry) -> Option<(ExecKind, Address)> {
    if is_native(e) {
        return native_shape(e).filter(|_| switched(ctx, e)).map(|(k, _, hooks)| (k, hooks));
    }
    super::entry::shape(e).ok().map(|(k, _, hooks)| (k, hooks))
}

/// Решение 617: класс шага пула менеджера с учётом нативной currency0: «нативный без крючка» (Hook::Native) или, как у
/// всех, «с крючком» — его запись не принимает никогда (live_rule.rs). None — не шаг менеджера. Ошибок нет.
pub fn class_of(e: &Entry, k: ExecKind, hooks: Address) -> Option<Class> {
    if is_native(e) && hooks == Address::ZERO {
        return super::live_proof::number(k).map(|kind| Class { kind, hook: Hook::Native });
    }
    super::live_proof::class_of(k, e.family.proto == Proto::InfinityStable, hooks)
}

/// Решение 617: класс шага принят записью пары (версия, сеть) — одно правило допуска, пробы и карточки. Ошибок нет.
pub fn accepted(e: &Entry, ver: Version, chain: Option<u64>, k: ExecKind, hooks: Address) -> bool {
    if is_native(e) && hooks == Address::ZERO {
        return native_accepted(ver, chain, k);
    }
    super::live_proof::accepted_for(ver, chain, k, e.family.proto == Proto::InfinityStable, hooks)
}

/// Решение 584: нативный пул допустим к исполнителю — S, версия v7; Д4 — код v7 уже сверён фоном (exec/native_warm.rs),
/// иначе первая сделка ждала бы узел. Крючок (решение 617) — не здесь: такой пул открывает только его проба. Ошибок нет.
pub(super) fn native_ok(ctx: &Ctx, e: &Entry, ver: Version) -> bool {
    ver == Version::V7 && switched(ctx, e) && super::onchain::ready_v7(ctx)
}

/// Решение 584: горячий путь — класс «нативный без крючка» вида шага принят записью пары (без строк). Ошибок нет.
fn native_accepted(ver: Version, chain: Option<u64>, k: ExecKind) -> bool {
    let Some(kind) = super::live_proof::number(k) else {
        return false;
    };
    let c = Class { kind, hook: Hook::Native };
    super::live_proof::verdicts_of(ver, chain).as_ref().is_ok_and(|l| l.iter().any(|x| x.class == c && x.accepted))
}

/// Решение 584: класс нативного шага принят записью пары (версия, сеть). Ошибки (текст): не принят.
pub(super) fn native_class(e: &Entry, ver: Version, chain: Option<u64>, k: ExecKind, hooks: Address) -> Result<(), String> {
    let c = class_of(e, k, hooks).ok_or("не шаг менеджера")?;
    super::live_proof::admits_in(ver, chain, super::live_proof::verdicts_of(ver, chain), c)
}
