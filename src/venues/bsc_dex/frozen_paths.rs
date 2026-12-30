//! Файл: venues/bsc_dex/frozen_paths.rs
//! Что делает: пути графа монеты для снимка котировки DEX (решение 217) — из живого кэша путей, без графа и перебора.
//! Вынесено из frozen.rs без изменений (решение 601: файл перерос 200 строк).
//! Решение 770: продажа за валюту возврата R, а путей к ней в памяти нет (их пишет только живая котировка, а за R она бывает не у каждого расчёта) — перебор идёт фоном
//! (find_later), расчёт его не ждёт: этот снимок считает по пулам монеты и промежуточных, следующий — уже по путям.
//! Кто вызывает: venues/bsc_dex/frozen.rs (take).
//! От чего зависит: quote/{route_cache, route_paths, route_best}.rs, pools/graph.rs.
//! Настройки: через quote/route_cache.rs — dex.route_paths_ttl_ms, dex.route_max_hops, dex.route_max_paths,
//! dex.route_search_max_paths, dex.route_max_pools_per_edge.

use std::collections::HashSet;
use std::sync::{Arc, LazyLock, Mutex};

use alloy_primitives::Address;

use crate::gateway::urgency::{self, Urgency};

use super::pools::graph::{PathsKey, Skeleton};
use super::quote::{Quoting, cpu, route_best, route_cache, route_paths};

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

/// Поиск путей: площадка, монета, валюта продажи.
type Hunt = (&'static str, Address, Address);

/// Что ищется сейчас. Второго такого поиска рядом нет.
static BUSY: LazyLock<Mutex<HashSet<Hunt>>> = LazyLock::new(Default::default);

/// Что делает: ищет пути монеты к валюте продажи фоном (место счёта — фоновое) и кладёт их в тот же кэш, что живая котировка. Срок жизни набора
/// (dex.route_paths_ttl_ms) не задан — кэша нет, искать незачем. Принимает: живое окружение, валюту продажи, монету, промежуточные. Ошибок нет: путей нет — следующий
/// снимок посчитает как этот.
pub(super) fn find_later(q: &Quoting, sold: Address, coin: Address, mids: &[Address]) {
    let (Ok(Some(_)), Ok(rt)) = (route_cache::ttl(&q.ctx), tokio::runtime::Handle::try_current()) else { return };
    let key = (q.ctx.place.id, coin, sold);
    if !BUSY.lock().unwrap_or_else(|p| p.into_inner()).insert(key) {
        return;
    }
    let (ctx, q, allowed) = (q.ctx.clone(), q.clone(), mids.iter().copied().collect::<HashSet<_>>());
    let work = Box::pin(async move {
        let (max_hops, max_paths) = route_paths::limits(&q.ctx)?;
        let search = route_cache::Search { usdt: sold, coin, allowed: &allowed, max_hops, max_paths, cap: route_best::search_cap(&q.ctx)? };
        let home = q.tokens.home();
        let dec = home.decimals(&q.ctx, home.usdt(&q.ctx)?).await?;
        route_cache::paths(&q.ctx, &q.reg, home, dec, &search).map(|_| ())
    });
    rt.spawn(urgency::scope(Urgency::Background, async move {
        let _ = cpu::run(&ctx, work).await;
        BUSY.lock().unwrap_or_else(|p| p.into_inner()).remove(&key);
    }));
}
