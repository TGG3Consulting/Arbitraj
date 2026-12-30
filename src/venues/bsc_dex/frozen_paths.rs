//! Файл: venues/bsc_dex/frozen_paths.rs
//! Что делает: пути графа монеты для снимка котировки DEX (решение 217) — из живого кэша путей, без графа и перебора.
//! Вынесено из frozen.rs без изменений (решение 601: файл перерос 200 строк).
//! Кто вызывает: venues/bsc_dex/frozen.rs (take).
//! От чего зависит: quote/{route_cache, route_paths, route_best}.rs, pools/graph.rs.
//! Настройки: через quote/route_cache.rs — dex.route_paths_ttl_ms, dex.route_max_hops, dex.route_max_paths,
//! dex.route_search_max_paths, dex.route_max_pools_per_edge.

use std::collections::HashSet;
use std::sync::Arc;

use alloy_primitives::Address;

use super::pools::graph::{PathsKey, Skeleton};
use super::quote::{Quoting, route_best, route_cache, route_paths};

/// Пути графа монеты, уже найденные живым кэшем (quote/route_cache.rs lookup — только чтение кэша, без графа и
/// перебора). Принимает: окружение котировки, USDT, монету, промежуточные. Возвращает: ключ и скелеты; None — настройки
/// графа не заданы (живая котировка графа тоже не работает) или набора в кэше нет. Ошибок нет.
pub(super) fn graph_paths(
    q: &Quoting,
    usdt: Address,
    coin: Address,
    mids: &[Address],
) -> Option<(PathsKey, Arc<Vec<Skeleton>>)> {
    let ctx = &q.ctx;
    let allowed: HashSet<Address> = mids.iter().copied().collect();
    let (max_hops, max_paths) = route_paths::limits(ctx).ok()?;
    let search = route_cache::Search {
        usdt,
        coin,
        allowed: &allowed,
        max_hops,
        max_paths,
        cap: route_best::search_cap(ctx).ok()?,
    };
    route_cache::lookup(ctx, &q.reg, &search).ok().flatten()
}
