//! Файл: venues/bsc_dex/pools/module_kinds/gate.rs
//! Что делает: перед отправкой — код и рынок видов решения 585 ч. 4 (книги ончейн, оракульные AMM) и launch_* на
//! последнем блоке. Вынесено из solidly_gate.rs fresh_cap (Н9).
//! Кто вызывает: exec/solidly_gate.rs. От чего зависит: pools/{books/load, oracle_read, launch_market, nami}.rs.
//! Настройки: dex.router, dex.module_runtime_hashes [DEX].
use serde_json::Value;

use crate::core::types::PoolRef;
use crate::gateway::errors::GatewayResult;

use super::super::super::ctx::Ctx;
use super::super::registry::Entry;
use super::super::{books, launch_market, nami, oracle_read};

/// Проверяет пул шага, если его вид из этого списка; `block` — последний блок, общий для шагов сделки (читается один
/// раз). Возвращает: да — вид проверен здесь. Ошибки: как у проверок вида, узел.
pub(in crate::venues::bsc_dex) async fn checked(ctx: &Ctx, e: &Entry, block: &mut Option<Value>) -> GatewayResult<bool> {
    let v = e.family.variant;
    if v.book_levels() {
        Box::pin(books::load::gate(ctx, e)).await?;
        return Ok(true);
    }
    let launch = match e.pool.reference {
        PoolRef::Singleton { manager, id } if v.launch() => Some((manager, id)),
        _ => None,
    };
    if !v.oracle_amm() && launch.is_none() {
        return Ok(false);
    }
    let at = match block {
        Some(at) => at,
        None => block.insert(nami::block(ctx, "latest").await?),
    };
    match launch {
        Some((manager, id)) if !v.oracle_amm() => {
            Box::pin(launch_market::check(ctx, e.family, manager, id, (e.pool.token0, e.pool.token1), at)).await?;
        }
        _ => Box::pin(oracle_read::gate(ctx, e, at)).await?,
    }
    Ok(true)
}
