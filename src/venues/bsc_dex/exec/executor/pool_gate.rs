//! Файл: venues/bsc_dex/exec/executor/pool_gate.rs
//! Что делает: решение 401 (t186) — одно правило исполнимости шага пула менеджера (Uniswap V4, Infinity CL / Bin /
//! Stable) исполнителем v3 для котировки и сделки (entry.rs fits и singleton → их зовут quote/graph_executor.rs all_via,
//! quote/graph_fit.rs, exec/executor/mod.rs takes, exec/cycle_gate.rs, check/probe_exec.rs, call::build). Дополняет
//! приёмку класса по записи симуляции (решение 400, live_proof.rs) фактом пробы ЭТОГО пула через исполнитель кошелька
//! окружения (pool_pass.rs):
//! - факт «прошёл обе стороны» — шаг исполним, даже если класс записью не принят (крючок, Infinity Stable, Bin);
//! - факт «отвергнут» (проба цикла крючков или откат пробы сделки) — шаг не исполним, даже если класс принят; маршрут
//!   идёт прежним путём (бандл / Universal Router — правило bundle_first), иначе сигнал с этой причиной;
//! - фактов нет или «не проверено» — как решение 400: только принятый класс.
//!
//! Кошелёк — окружения (ctx_wallet.rs: счёт сделки или строка «Пробы»); у кошелька без исполнителя фактов нет.
//! Решение 617: факт пула с крючком действует не дольше двух hooks.recheck_interval_s и только на том коде крючка, на
//! котором проба прошла (check/hook_code.rs) — нативный и ERC-20 одинаково.
//! Решение 584 (Б): пул с нативной currency0 (pools/v4_native.rs) — только при dex.v4_native_exec = да, исполнителем v7;
//! класс — «нативный без крючка» (live_class.rs Hook::Native) записи v7 сети. Дополнение И: и Infinity CL /
//! Bin (классы 20N / 21N), пул шага — Vault.
//! Ревью t186 (Н1): решение (decide, admitted) — без замков общих структур и без строк: адрес исполнителя — снимок
//! кошельков (Ctx::exec_info), вид итога пула — снимок pool_pass::kind_for, класс — live_proof::accepted (OnceLock). Текст
//! причины строит только admits (лениво, при отказе: журнал, сигнал, сделка).
//! Нативный шаг (форма, класс) — pool_gate_native.rs.
//! Кто вызывает: exec/executor/{entry, call}.rs.
//! От чего зависит: exec/executor/{live_proof, pool_pass}.rs, pools/{registry, families, exec_kind}.rs, ctx.rs,
//! ctx_wallet.rs (exec_info), ctx_chain.rs (chain_id — сеть площадки без строк, ревью t235).
//! Настройки: нет (читается dex.evm_chain_id — ячейкой Ctx).

use alloy_primitives::Address;

use super::super::super::ctx::Ctx;
use super::super::super::pools::exec_kind::ExecKind;
use super::super::super::pools::families::Proto;
use super::super::super::pools::registry::Entry;
use super::super::super::pools::v4_native::is_native;
use super::super::super::pools::v4_native_gate::switched;
use super::code::Version;
use super::pool_pass::{self, Gated, Kind};

/// Чем шаг допущен.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Admit {
    /// Не шаг менеджера или класс принят записью (решение 400), фактов против пула нет.
    Record,
    /// Класс записью не принят — пул прошёл пробу через исполнитель кошелька (решение 401).
    Pass,
}

/// Почему не допущен (без текста — текст строит admits).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refuse {
    /// Класс записью не принят, пул пробу не прошёл (не было или «не проверено»).
    Class,
    /// Пул отвергнут пробой или откатом пробы сделки.
    Rejected,
}

/// Горячий путь (ревью t186, Н1): решение без замков общих структур и без строк. Принимает: окружение, пул, вид шага,
/// крючок ключа. Возвращает: чем допущен или почему нет. Ошибок иных нет.
pub fn decide(ctx: &Ctx, e: &Entry, k: ExecKind, hooks: Address) -> Result<Admit, Refuse> {
    if super::live_proof::number(k).is_none() {
        return Ok(Admit::Record);
    }
    // Решение 441 (ревью, п. 1): запись сверяется с кодом версии исполнителя кошелька (версия не сверена — v3, как
    // до решения).
    // Решение 461: и записью сети площадки кошелька (dex.evm_chain_id) — записи для пары нет, класс не принят.
    let ver = ctx.exec_info().and_then(|(_, v)| v).unwrap_or(Version::V3);
    // Ревью t235: сеть — поле окружения (ячейка ctx_chain.rs), без Store::resolve и выделений.
    let chain = ctx.chain_id();
    // Решение 584 (Б): пул с нативной currency0 — только при S и исполнителем v7 (модуль); класс — «нативный без крючка»
    // записи v7 сети. Решение 617: с крючком — только фактом пробы (ниже), как ERC-20.
    if is_native(e) && !super::pool_gate_native::native_ok(ctx, e, ver) {
        return Err(Refuse::Class);
    }
    // Решение 617: класс 23 записей до паузы держится на коде хранилища (live_vault.rs).
    let bound = k != ExecKind::BalancerV3 || super::live_vault::ok(ctx, e.family.id, ver, chain);
    let record = bound && super::pool_gate_native::accepted(e, ver, chain, k, hooks);
    let by_record = if record {
        Ok(Admit::Record)
    } else {
        Err(Refuse::Class)
    };
    let Some((x, _)) = ctx.exec_info() else {
        return by_record;
    };
    // Решение 617: у пула с крючком «прошёл» держится, пока не вышел срок и не сменился код крючка (pool_pass.rs kind_for).
    match pool_pass::kind_for(ctx.place.id, x, &e.pool.reference, !hooks.is_zero()) {
        Some(Kind::Passed) if record => Ok(Admit::Record),
        Some(Kind::Passed) => Ok(Admit::Pass),
        Some(Kind::Rejected) => Err(Refuse::Rejected),
        Some(Kind::Unchecked) | None => by_record,
    }
}

/// Горячий путь: допущен ли шаг (decide без причины). Ошибок нет.
pub fn admitted(ctx: &Ctx, e: &Entry, k: ExecKind, hooks: Address) -> bool {
    decide(ctx, e, k, hooks).is_ok()
}

/// Исполним ли шаг пула исполнителем кошелька окружения — с причиной отказа (строится только при отказе). Принимает:
/// окружение, пул, вид шага, крючок ключа. Возвращает: чем допущен или причину. Ошибок иных нет.
pub fn admits(ctx: &Ctx, e: &Entry, k: ExecKind, hooks: Address) -> Result<Admit, String> {
    decide(ctx, e, k, hooks).map_err(|r| refusal(ctx, e, k, hooks, r))
}

/// Текст отказа (не горячий путь: полный факт и имя кошелька). Ошибок нет.
fn refusal(ctx: &Ctx, e: &Entry, k: ExecKind, hooks: Address, r: Refuse) -> String {
    let fact = ctx
        .exec_info()
        .and_then(|(x, _)| pool_pass::get(ctx.place.id, x, &e.pool.reference));
    let line = pool_pass::line(&ctx.wallet_name(), fact.as_ref());
    match r {
        Refuse::Rejected => line,
        Refuse::Class if is_native(e) => {
            let ver = ctx.exec_info().and_then(|(_, v)| v).unwrap_or(Version::V3);
            let class = if !switched(ctx, e) {
                format!("dex.v4_native_exec [{}] не включена — нативный пул исполнителем не идёт", e.family.id)
            } else if ver != Version::V7 {
                format!("нативная currency0 — только исполнитель v7 (у кошелька {})", ver.label())
            } else if !super::onchain::ready_v7(ctx) {
                "исполнитель v7 ещё не сверен с сетью (фоновая сверка) — нативный шаг закрыт до неё".into()
            } else {
                super::pool_gate_native::native_class(e, ver, super::live_proof::chain_of(ctx), k, hooks).err().unwrap_or_default()
            };
            format!("{class}; этот пул: {line}")
        }
        Refuse::Class => {
            let stable = e.family.proto == Proto::InfinityStable;
            let ver = ctx.exec_info().and_then(|(_, v)| v).unwrap_or(Version::V3);
            let chain = super::live_proof::chain_of(ctx);
            let vault = (k == ExecKind::BalancerV3).then(|| super::live_vault::why(ctx, e.family.id, ver, chain)).flatten();
            let class = super::live_proof::admits_for(ver, chain, k, stable, hooks).err().or(vault).unwrap_or_default();
            format!("{class}; этот пул: {line}")
        }
    }
}

/// Пул шага менеджера для вызова исполнителя (pool_pass::on_sim): ссылка и крючок ключа. None — не шаг менеджера или
/// нет ключа. Ошибок нет.
pub fn gated(e: &Entry) -> Option<Gated> {
    e.family.executor_kind.filter(|k| k.singleton())?;
    let hooks = e.key.as_ref()?.hooks();
    Some(Gated {
        pool: e.pool.reference.clone(),
        hooks,
    })
}
