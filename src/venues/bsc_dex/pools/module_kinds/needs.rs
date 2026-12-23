//! Файл: venues/bsc_dex/pools/module_kinds/needs.rs
//! Что делает: настройки, без которых вид с модулем шага не подключается: EulerSwap, книги ончейн, оракульные AMM,
//! Stabull, Maverick V1. Вынесено из families.rs required (Н9, решение 585 ч. 4); порядок и состав — прежние.
//! Кто вызывает: pools/families.rs (required). От чего зависит: families.rs, books/load.rs, oracle_fresh.rs.
use super::super::exec_kind::ExecKind;
use super::super::families::Family;
use super::super::family_variant::Variant;

/// Модуль шага исполнителя.
const MODULE: [&str; 2] = ["dex.router", "dex.module_runtime_hashes"];

/// Вид из этого списка. Ошибок нет.
pub(in crate::venues::bsc_dex::pools) fn own(f: &Family) -> bool {
    let v = f.variant;
    v.euler() || v.book_levels() || v.oracle_amm() || matches!(v, Variant::Stabull | Variant::MaverickOne)
}

/// Настройки вида (own). Ошибок нет.
pub(in crate::venues::bsc_dex::pools) fn list(f: &Family) -> Vec<&'static str> {
    let v = f.variant;
    if v.book_levels() {
        return super::super::books::load::required(v);
    }
    if v.oracle_amm() {
        return super::super::oracle_fresh::required(v);
    }
    let mut list = vec!["dex.factory"];
    if v == Variant::MaverickOne {
        list.extend(["dex.quoter", "dex.factory_runtime_hash", "dex.quoter_runtime_hash"]);
    } else {
        list.push("dex.factory_runtime_hash");
    }
    if v.euler() {
        list.extend(["dex.quoter", "dex.quoter_runtime_hash"]);
    }
    list.push("dex.pmm_ladder_usd");
    if v.euler_v2() {
        list.push("dex.euler_registry");
    }
    let module = if v.euler() { f.executor_kind == Some(ExecKind::Balancer) } else { f.tradable };
    if module {
        list.extend(MODULE);
    }
    list
}
