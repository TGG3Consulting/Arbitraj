//! Файл: venues/bsc_dex/quote/graph_executor.rs
//! Что делает: правила исполнимости графового маршрута через свой исполнитель ArbExecutor (решение 122, часть X;
//! вынесено из quote/graph_exec.rs): каждый шаг — вид шага исполнителя при заданном exec.executor_address (пометка
//! части F, pools/exec_kind.rs) и пул со своим контрактом; форма Universal Router (прямая / умный путь) исполнителем
//! не идёт; монета с налогом на входе — только один первый шаг «вход переводом в пул» на весь вход (ревью 122, п. 3).
//! Решение 584 (A2): native_form — форма маршрута с нативным Uniswap V4 (до любого Ok), ur_form — нативный хоп только при
//! воротах UR (pools/v4_native_gate.rs).
//! Кто вызывает: quote/graph_exec.rs (executable), тесты.
//! От чего зависит: pools/{exec_kind, families}.rs, exec/executor/entry.rs, quote/path.rs.
//! Настройки: exec.executor_address [bsc_dex] (через exec_kind::via_executor).

use alloy_primitives::Address;

use super::super::ctx::Ctx;
use super::super::exec::executor::entry;
use super::super::pools::exec_kind::{self, ExecKind};
use super::super::pools::families::smart_ok;
use super::super::pools::v4_native::is_native;
use super::super::pools::v4_native_gate::{self, Gate};
use super::path::Path;

/// Пойдёт ли маршрут через исполнитель: у каждого шага вид шага исполнителя при заданном адресе
/// (pools/exec_kind.rs::via_executor — пометка части F) и у пула свой контракт (exec/executor/entry.rs::fits — ревью t181
/// Н1: у пула менеджера ещё ключ без нативной валюты).
/// Ошибок нет.
pub fn all_via(ctx: &Ctx, legs: &[Path]) -> bool {
    legs.iter()
        .flat_map(|p| p.hops.iter())
        .all(|h| exec_kind::via_executor(ctx, h.entry.family) && entry::fits_ok(ctx, &h.entry))
}

/// Форма Universal Router (как graph_form: прямая или умный путь) — тогда исполнитель не используется. Ошибок нет.
pub fn ur_form(ctx: &Ctx, legs: &[Path]) -> bool {
    let hops = || legs.iter().flat_map(|p| p.hops.iter());
    if hops().any(|h| h.entry.family.fork) {
        return false;
    }
    // Решение 584 (A2): нативный хоп — форма UR только при воротах UR (S ∧ G_rec).
    if !hops().all(|h| v4_native_gate::allows(ctx, &h.entry, Gate::Ur)) {
        return false;
    }
    let single = legs.len() == 1 && legs[0].hops.len() == 1;
    (single && hops().all(|h| h.entry.family.tradable))
        || hops().all(|h| smart_ok(ctx, h.entry.family))
}

/// Решение 584 (A2): форма маршрута с нативным Uniswap V4 — до любого Ok в graph_exec.rs executable (иначе merge отдаёт
/// неисполнимый граф вместо классики). Нет нативного хопа — None (прежние правила). Монета сделки нативная (решение 62) —
/// отказ. Нативный хоп без ворот UR — только исполнитель (all_via: entry::fits — исполнитель v7 окружения), иначе отказ;
/// все нативные хопы с воротами UR — None (форма UR, как раньше; бандл — только когда формы UR нет).
/// Принимает: окружение, доли, нативная ли монета, что продаёт сделка (taxed_in). Возвращает: None или итог executable. Ошибок иных нет.
pub fn native_form(ctx: &Ctx, legs: &[Path], native: bool, sold: Option<Address>) -> Option<Result<(), String>> {
    let hops = || legs.iter().flat_map(|p| p.hops.iter()).filter(|h| is_native(&h.entry));
    let first = hops().next()?;
    if native {
        return Some(Err(format!(
            "решение 62: монета сделки нативная, а на пути пул Uniswap V4 с нативной монетой ({} {:?}) — сигнал (решение 584)",
            first.entry.family.id, first.entry.pool.reference
        )));
    }
    let h = hops().find(|h| !v4_native_gate::allows(ctx, &h.entry, Gate::Ur))?;
    if all_via(ctx, legs) {
        return Some(tax_of(legs, sold));
    }
    Some(Err(v4_native_gate::refusal(ctx, &h.entry, Gate::Exec)))
}

/// Налоговая ли монета на ВХОДЕ маршрута (решение 146): у первого шага какой-либо доли монета пула — вход шага (продажа
/// монеты пула) и налог продажи ИМЕННО этого пула > 0 (Hop.usable.tax_pct). Решение 750: `sold` — монета, которую продаёт сделка
/// (None — покупка): её вход виден и у перевёрнутой записи пула. Ошибок нет.
pub fn taxed_in(legs: &[Path], sold: Option<Address>) -> bool {
    legs.iter()
        .filter_map(|p| p.hops.first())
        .any(|h| (h.token_in == h.entry.coin || sold == Some(h.token_in)) && h.usable.tax_pct > rust_decimal::Decimal::ZERO)
}

/// Ревью 122, пункт 3: монета с налогом на ВХОДЕ через исполнитель платит налог один раз, только если весь вход берёт
/// единственный первый шаг вида «вход переводом в пул» (V2 / SOLIDLY / DODO / WOO — прямой вход владелец → пул,
/// contracts/README.md). Иначе вход идёт кошелёк → исполнитель → пул (налог дважды; V3 / ALGEBRA / MAVERICK пул
/// откатит обмен по недобору) — неисполнимо, сигнал с причиной. Налоговость входа — по налогу пула первого шага
/// (taxed_in, решение 146). Принимает: доли.
pub fn tax(legs: &[Path]) -> Result<(), String> {
    tax_of(legs, None)
}

/// Решение 750: tax с монетой, которую продаёт сделка (`sold`, см. taxed_in). Ошибки: как tax.
pub fn tax_of(legs: &[Path], sold: Option<Address>) -> Result<(), String> {
    if !taxed_in(legs, sold) {
        return Ok(());
    }
    if legs.len() > 1 {
        return Err(format!(
            "у монеты налог на входе: через исполнитель маршрут из {} долей платит налог дважды (кошелёк → исполнитель → \
             пул) — сигнал",
            legs.len()
        ));
    }
    let first = legs.first().and_then(|p| p.hops.first());
    match first.and_then(|h| h.entry.family.executor_kind) {
        Some(
            ExecKind::V2
            | ExecKind::Solidly
            | ExecKind::Dodo
            | ExecKind::Woo
            | ExecKind::NomiStable
            | ExecKind::KyberDmm
            | ExecKind::Lb
            | ExecKind::Lb20,
        ) => Ok(()),
        k => Err(format!(
            "у монеты налог на входе: первый шаг исполнителя {} — вход через исполнитель (налог дважды, пул откатит \
             обмен); прямой вход только у V2 / SOLIDLY / DODO / WOO / NOMI_STABLE / KYBER_DMM / LB / LB20 — \
             сигнал",
            k.map(ExecKind::name).unwrap_or("—")
        )),
    }
}
