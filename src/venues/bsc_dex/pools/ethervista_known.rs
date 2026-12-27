//! Файл: venues/bsc_dex/pools/ethervista_known.rs
//! Что делает: решение 707 (Г2, Н6) — запас ETH модуля EtherVista, известный котировке без запроса к узлу. Запас читается в фоне
//! вместе с состоянием пары (каждый блок, один раз на модуль и блок) и помнится. Продажа шагом модуля, чей сбор больше запаса, в
//! маршрут не берётся: у пути «биржа → DEX» иначе монета была бы уже куплена, а отказ пришёл бы только перед отправкой. Запас ещё
//! не прочитан — тоже не берётся. Покупке запас не нужен; прямую продажу через официальный роутер правило не трогает.
//! Кто вызывает: pools/ethervista.rs load (note); quote/temple_budget.rs (check), quote/vista_pricing.rs (covers).
//! От чего зависит: pools/{ethervista_registry, nami_batch, registry}.rs, quote/path.rs. Настройки: dex.router [DEX].

use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};

use alloy_primitives::{Address, B256, U256};
use serde_json::Value;
use tokio::sync::OnceCell;

use super::super::ctx::Ctx;
use super::super::quote::path::Path;
use super::ethervista_registry::IVista;
use super::family_variant::Variant;
use super::registry::Entry;
use super::{families::Family, nami_batch as batch};
use crate::core::types::PoolState;
use crate::gateway::errors::{ErrorCode, GatewayResult};

/// Причина отказа: одна у котировки и у проверки перед отправкой.
pub const SHORT: &str = "EtherVista: запас ETH модуля меньше сбора за продажу — внесите запас (карточка DEX → «Модуль рынка»)";

/// Чтение на блоке и последний известный запас модуля.
struct Known {
    module: Address,
    at: B256,
    cell: Arc<OnceCell<U256>>,
    last: Option<U256>,
}

static KNOWN: LazyLock<Mutex<HashMap<(&'static str, &'static str), Known>>> = LazyLock::new(Default::default);

/// Запас модуля `module` DEX прочитан. Ошибок нет.
pub fn set(ctx: &Ctx, f: &Family, module: Address, at: B256, reserve: U256) {
    let mut all = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    let k = all.entry((ctx.place.id, f.id)).or_insert_with(|| Known { module, at, cell: Default::default(), last: None });
    if k.module != module {
        *k = Known { module, at, cell: Default::default(), last: None };
    }
    k.last = Some(reserve);
}

/// Читает запас модуля на блоке `tag`, если этого ещё не сделала другая пара. Не вышло — прежнее значение. Ошибок нет.
pub(super) async fn note(ctx: &Ctx, f: &Family, tag: &Value) {
    let Some(at) = tag["blockHash"].as_str().and_then(|s| s.parse::<B256>().ok()) else { return };
    let (Some(_), Ok(module)) = (f.executor_kind, ctx.dex_addr("dex.router", f.id)) else { return };
    let cell = {
        let mut all = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
        let k = all.entry((ctx.place.id, f.id)).or_insert_with(|| Known { module, at, cell: Default::default(), last: None });
        if k.module != module {
            *k = Known { module, at, cell: Default::default(), last: None };
        } else if k.at != at {
            (k.at, k.cell) = (at, Default::default());
        }
        k.cell.clone()
    };
    if cell.initialized() {
        return;
    }
    let ask = || async {
        let [raw] = batch::read(ctx, [batch::view(tag, module, IVista::feeReserveCall {})]).await?;
        batch::decode(&raw, IVista::feeReserveCall {})
    };
    if let Ok(reserve) = cell.get_or_try_init(ask).await {
        set(ctx, f, module, at, *reserve);
    }
}

/// Хватает ли известного запаса на этот обмен шагом модуля. Да — и у любого другого пула. Ошибок нет.
pub fn covers(ctx: &Ctx, e: &Entry, token_in: Address) -> bool {
    let PoolState::EtherVista(s) = &e.pool.state else { return true };
    if e.family.variant != Variant::EtherVista || e.family.executor_kind.is_none() || token_in == s.wrapped {
        return true;
    }
    let Ok(module) = ctx.dex_addr("dex.router", e.family.id) else { return false };
    let all = KNOWN.lock().unwrap_or_else(PoisonError::into_inner);
    all.get(&(ctx.place.id, e.family.id)).filter(|k| k.module == module).and_then(|k| k.last).is_some_and(|have| have >= s.sell_fee)
}

/// Проверка пути: каждая продажа восстанавливает запас, поэтому хопы сверяются по одному. Ошибки: NoRoute — SHORT.
pub(in crate::venues::bsc_dex) fn check(ctx: &Ctx, paths: &[&Path]) -> GatewayResult<()> {
    if paths.iter().flat_map(|p| &p.hops).all(|h| covers(ctx, &h.entry, h.token_in)) {
        return Ok(());
    }
    Err(ctx.err(ErrorCode::NoRoute, SHORT))
}
