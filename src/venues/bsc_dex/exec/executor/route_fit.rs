//! Файл: venues/bsc_dex/exec/executor/route_fit.rs
//! Что делает: годится ли пул хопа готового маршрута для шага исполнителя — вынесено из entry.rs (решение 625). Хоп несёт только
//! семейство и ссылку; видам, чей шаг зависит от записи реестра (модуль, пара валют, ключ менеджера), нужна она сама — тогда
//! правило то же, что у котировки (entry.rs fits_ok). Прочим хватает вида шага и ссылки, а пара, пускающая только свой роутер
//! (pools/router_only.rs), шагом не идёт.
//! Кто вызывает: exec/executor/mod.rs (takes) — через entry::route_fits; тесты.
//! От чего зависит: exec/executor/entry.rs (fits_ok, supported), pools/{registry, router_only}.rs. Настройки: нет.

use crate::core::types::PoolRef;

use super::super::super::ctx::Ctx;
use super::super::super::pools::families::Family;
use super::super::super::pools::family_variant::Variant;
use super::super::super::pools::registry::Registry;
use super::super::super::pools::router_only;
use super::entry::{fits_ok, supported};

/// Годится ли пул `r` семейства `f` (см. шапку). Принимает: окружение, реестр, семейство, ссылку. Ошибок нет.
pub fn route_fits(ctx: &Ctx, reg: &Registry, f: &Family, r: &PoolRef) -> bool {
    let v = f.variant;
    let by_entry = v.euler()
        || v.fluid_lite()
        || v.ambient()
        || v.motoswap()
        || v.aqua()
        || v.llamma()
        || v.ammalgam()
        || v.defiplaza()
        || matches!(
            v,
            Variant::Mooniswap | Variant::YieldBasis | Variant::Brokerbot | Variant::BancorLegacy
        );
    if by_entry {
        return reg
            .entry(r)
            .is_some_and(|e| e.family.id == f.id && e.family.variant == v && fits_ok(ctx, &e));
    }
    if f.executor_kind.is_some_and(|k| k.singleton()) {
        return reg.entry(r).is_some_and(|e| fits_ok(ctx, &e));
    }
    supported(f, r).is_ok() && !router_only::on(ctx.place.id, r)
}
