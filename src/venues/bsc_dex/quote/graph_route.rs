//! Файл: venues/bsc_dex/quote/graph_route.rs
//! Что делает: котировка маршрута по локальному графу токенов (решение 80). Строит граф (pools/graph.rs), перечисляет
//! пути USDT ↔ монета (quote/route_paths.rs), оценивает каждый путь нашей математикой (quote/route_calc.rs),
//! делит объём между путями/пулами (сплит, quote/graph_split.rs — решения 38, 80) и собирает котировку ядру через
//! quote/costs.rs с маршрутом по долям (RouteMode::Graph). Фаза 80, PR 80.4 — оценка и сплит; PR 80.5a — врезка.
//! Решение 189: набор путей — quote/route_cache.rs (кэш на dex.route_paths_ttl_ms, записи пулов свежие).
//! Решение 187: при заданной dex.route_search_max_paths перебор идёт короткими путями первыми, а в сплит попадают
//! dex.route_max_paths ЛУЧШИХ путей по расчёту (quote/route_best.rs), а не первые найденные.
//! Решение 122 R1: при dex.route_gas_aware = да сплит выбирает доли и пути по чистому выходу (газ пути в USDT —
//! quote/route_gas.rs). Исполнимость маршрута как есть (DexRoute.executable, решение 84; R2/R3 решения 122) —
//! quote/graph_exec.rs: неисполнимый — сигнал/карточка, авто-сделкой не исполняется (exec/trade.rs отказывает).
//! Нативную монету (BNB) не маршрутизирует через V4 / Infinity (решение 62, native_ok). Выбор котировки-на-сделку
//! среди исполнимых маршрутов — merge() (решение 84 вариант Б): graph-режим не исполняет хуже классики.
//! Решение 300: quote_fit — при неисполнимом лучшем маршруте ещё лучший исполнимый (quote/graph_fit.rs); quote — без него.
//! Решение 311 (А): подготовка глубины (pools/depth_key.rs Prep) — одна на котировку для допуска всех хопов всех путей;
//! dex.quote_prep_once = нет — на каждый хоп, как до 311 А (не задана — одна на котировку, решение Тиграна 16.11).
//! Решение 312: замер этапов (quote/quote_timing.rs stage) — только когда котировка меряется; иначе часов нет. Отдельные
//! этапы — и подготовка глубины (Prep), и снимок путей для повтора (Snapshot).
//! Решения 336 (п. 2б), 363: внутри подбора объёма набор путей, decimals и допуск хопов — один раз
//! на подбор (quote/graph_reuse.rs, состояние пулов сверяется на каждой точке); отбор и сплит — на dex.quote_threads
//! потоках (quote/route_best.rs, graph_split.rs). Не заданы — как раньше.
//! Кто вызывает: quote/routing.rs за переключателем dex.router_mode (merge, quote; решение 271 — quote и при NoRoute
//! классики); exec/trade.rs, exec/executor/mod.rs, exec/dry_build.rs (graph_form — реэкспорт из graph_exec.rs); тесты.
//! От чего зависит: pools/graph.rs, quote/route_paths.rs, quote/route_calc.rs, quote/graph_legs.rs (и decimals), quote/graph_split.rs, quote/abandon.rs (решение 301: брошенный расчёт — до отбора и сплита выход, без записи журнала),
//! quote/mid_gate.rs (решение 750), quote/graph_exec.rs, quote/route_best.rs, quote/route_gas.rs, quote/costs.rs, quote/select.rs, quote/via.rs (Via), quote/steps.rs, tokens.rs.
//! Настройки: dex.quote_threads (решение 336), dex.quote_prep_once (решение 311 А, через graph_legs::prep_once), dex.route_max_hops, dex.route_max_paths, dex.route_search_max_paths, dex.route_max_pools_per_edge, dex.route_gas_aware,
//! dex.native_wrapped (газ в USDT при учёте газа), smart.split_step_pct, smart.max_splits, dex.intermediate_* [bsc_dex];
//! через вызываемые — глубина (решение 73), допуск пула, channel.*, dex.bundle_max_routers.

use std::collections::HashSet;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;

use crate::core::types::{Asset, Quote, RouteMode, Side};
use crate::gateway::errors::{ErrorCode, GatewayResult};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::exec::{native, native_exec};
use super::super::pools::graph_read;
use super::graph_split::{self, Cand};
use super::quote_timing::{self, Count, Stage, stage};
use super::route_gas::{self, GasUsdt};
use super::route_paths::RoutePath;
use super::steps::Names;
use super::via::Via;
use super::{
    Quoting, abandon, costs, graph_exec, graph_fit, graph_legs, graph_reuse, pick, route_best,
    route_cache, route_paths,
};

pub use super::graph_exec::{GraphForm, graph_form};

/// Котировка по графу. Принимает: расчёт путей (монета, сторона, налоги, decimals монеты/USDT), тикеры, монету,
/// количество, цену газа (wei). Возвращает: котировку ядру (доли маршрута, затраты, средняя цена).
/// Ошибки: NotConfigured (настройки графа/сплита), NoRoute (путей нет / не допущены / объём не делится), узел (decimals).
pub async fn quote(
    v: &Via<'_>,
    names: &Names<'_>,
    asset: &Asset,
    qty: Decimal,
    gas: U256,
) -> GatewayResult<Quote> {
    quote_fit(v, names, asset, qty, gas, false)
        .await
        .map(|(q, _)| q)
}

/// Решение 300: как quote; `fit` = да и лучший маршрут неисполним — ещё лучший ИСПОЛНИМЫЙ (quote/graph_fit.rs).
/// Возвращает: котировку графа и лучший исполнимый (None — не искали, лучший исполним или исполнимого нет).
/// Ошибки: как quote.
pub async fn quote_fit(
    v: &Via<'_>,
    names: &Names<'_>,
    asset: &Asset,
    qty: Decimal,
    gas: U256,
    fit: bool,
) -> GatewayResult<(Quote, Option<graph_fit::Fit>)> {
    let ctx = &v.q.ctx;
    // Решение 129: граф — один на состояние реестра (pools/graph.rs cached), а не новый на каждую котировку.
    // Свежесть головы проверяет вызывающий (quote/mod.rs). Решение 301 (е): номер блока в ключ графа больше не входит
    // (build его не читает) — граф не перестраивается на каждом блоке без смены реестра.
    let allowed: HashSet<Address> = v.q.mids.active(ctx).iter().map(|m| m.address).collect();
    let (max_hops, max_paths) = route_paths::limits(ctx)?;
    // Решение 187: задан предел перебора — короткие пути первыми, затем отбор max_paths лучших (route_best.rs);
    // не задан — как раньше: первые max_paths путей обхода.
    let cap = route_best::search_cap(ctx)?;
    // Решение 189: набор путей — из кэша на dex.route_paths_ttl_ms (записи пулов свежие из реестра); не задана —
    // граф (pools/graph.rs cached) и перебор на каждой котировке, как раньше.
    let search = route_cache::Search {
        usdt: v.usdt,
        coin: v.coin,
        allowed: &allowed,
        max_hops,
        max_paths,
        cap,
    };
    // Решение 312: признак замера — один раз на котировку графа.
    let on = quote_timing::active();
    // Решения 336 (п. 2б), 363: внутри подбора объёма набор путей, decimals и допуск хопов — из короба подбора
    // (quote/graph_reuse.rs; состояние пулов сверяется на каждой точке, настройки сменились — всё заново). Короба нет —
    // как раньше.
    let native = native::is_native(ctx, asset);
    let reuse = graph_reuse::slot(v, &search, native);
    let cached = reuse
        .as_ref()
        .and_then(|(s, k)| s.get(k))
        .filter(|a| a.fresh_settings(ctx.settings.generation()));
    let admitted = match cached {
        Some(a) => graph_reuse::refresh(v, &a, on),
        None => {
            let mut paths = stage(Stage::Paths, on, || {
                {
                // Решение 770: граф один на площадку, глубина рёбер — в её расчётной монете.
                let dec = v.q.tokens.home_dec(ctx, v.usdt_dec).map_err(|why| ctx.err(ErrorCode::StaleData, why))?;
                route_cache::paths(ctx, &v.q.reg, v.q.tokens.home(), dec, &search)
            }
            })?;
            // Решение 62: нативную монету (BNB) не маршрутизируем через V4 / Infinity (CL, Bin) — путь не проверен
            // живой записью; как в классике (quote/mod.rs фильтрует пулы по native::pool_ok). Для ненативных — без фильтра.
            if native {
                paths.retain(|p| native_ok_at(ctx, v.coin, p));
            }
            if paths.is_empty() {
                return Err(ctx.err(
                    ErrorCode::NoRoute,
                    format!(
                        "{}: граф не нашёл путей {} ↔ монета",
                        asset.ticker,
                        super::super::place_label::quote(ctx)
                    ),
                ));
            }
            let t = quote_timing::now_if(on);
            let dec = graph_legs::decimals(v, &paths).await;
            quote_timing::add(Stage::Decimals, t);
            let dec = dec?;
            quote_timing::paths_in(on, &paths);
            // Решение 311 (А, В): одна подготовка глубины на котировку, путь во владение — quote/graph_reuse.rs admit.
            let (list, keep) = graph_reuse::admit(v, paths, dec, on, reuse.is_some());
            if let (Some((s, k)), Some(a)) = (reuse, keep) {
                s.put(k, a);
            }
            list
        }
    };
    // R1 (решение 122): газ пути в USDT для выбора — только при dex.route_gas_aware = да.
    let gas_aware = route_gas::enabled(ctx);
    let conv = if gas_aware {
        Some(stage(Stage::GasUsdt, on, || {
            GasUsdt::new(ctx, &v.q.reg, (v.usdt, v.usdt_dec), gas).map(|g| g.through(v.q.tokens.home()).turned(v.q.any_side()))
        })?)
    } else {
        None
    };
    let mut cands = Vec::new();
    let mut why = Vec::new();
    // Решение 750: путь, который отвергнут сборка или затраты, — мимо с причиной (quote/mid_gate.rs).
    let mut gate = super::mid_gate::Gate::new(v, native);
    for legs in admitted {
        match legs {
            Ok(legs) => {
                if let [leg] = legs.as_slice()
                    && super::v2_fallback::excluded(&leg.entry)
                {
                    continue;
                }
                if legs.len() > 1 && super::nami_routes::contains(&legs) {
                    why.push("Составной путь включает внешний callback Nami".into());
                    continue;
                }
                if let Err(w) = gate.check(v, &legs) {
                    why.push(w);
                    continue;
                }
                let g = match &conv {
                    Some(c) => stage(Stage::GasUsdt, on, || c.path_with(&legs, Some(&v.q.gas)))?,
                    None => Decimal::ZERO,
                };
                cands.push(Cand::new(legs, g));
            }
            Err(w) => why.push(w),
        }
    }
    quote_timing::count(Count::PathsOk, cands.len() as u64);
    if cands.is_empty() {
        return Err(ctx.err(
            ErrorCode::NoRoute,
            format!(
                "{}: граф — нет допущенного пути ({})",
                asset.ticker,
                why.join("; ")
            ),
        ));
    }
    // Решение 301 (в): срок расчёта вышел — отбор и сплит не считаем.
    abandon::check(ctx, "отбор путей и сплит графа")?;
    // Решение 300: снимок путей до отбора — только когда повтор возможен (иначе без затрат).
    let pool = fit.then(|| stage(Stage::Snapshot, on, || graph_fit::snapshot(&cands)));
    if cap.is_some() {
        let (kept, miss) = stage(Stage::Best, on, || {
            route_best::best_why(ctx, cands, v.side, qty, v.taxes, max_paths)
        })?;
        cands = kept;
        if cands.is_empty() {
            // Причины расчёта путей (без повторов) — в тот же отказ: раньше их не было (живой бот Base 29.11.2026).
            return Err(ctx.err(
                ErrorCode::NoRoute,
                format!(
                    "{}: граф — ни один путь не взял первую долю объёма ({})",
                    asset.ticker,
                    miss.join("; ")
                ),
            ));
        }
    }
    abandon::check(ctx, "сплит графа")?;
    let legs = stage(Stage::Split, on, || {
        graph_split::split(ctx, &mut cands, v.side, qty, v.taxes, gas_aware)
    })?;
    // Решения 39 и 146: налоговые правила исполнимости — по налогу ПУЛА каждого шага (Usable.tax_pct), не монеты.
    let exec = stage(Stage::Exec, on, || {
        graph_exec::executable_for(ctx, &legs, native::is_native(ctx, asset), v.sold())
    });
    let mut quote = stage(Stage::Costs, on, || {
        let m = RouteMode::Graph;
        costs::quote(ctx, asset, v.side, qty, &legs, m, v.taxes, gas, names)
    })?;
    let failed = exec.is_err();
    if let Some(r) = quote.route.as_mut() {
        r.executable = exec.is_ok();
        r.exec_note = exec.err();
    }
    let found = match pool {
        Some(pool) if failed => {
            // Ревью t132 (В3): брошенный расчёт не тратит ядро на повтор графа (до трёх сплитов).
            abandon::check(ctx, "повтор графа (решение 300)")?;
            let a = graph_fit::Ask {
                v,
                names,
                asset,
                qty,
                gas,
                cap,
                max_paths,
                gas_aware,
            };
            let t = quote_timing::now_if(on);
            let found = graph_fit::best(&a, &pool, &quote).await;
            quote_timing::add(Stage::Fit, t);
            found
        }
        _ => None,
    };
    Ok((quote, found))
}

/// Выбор котировки-НА-СДЕЛКУ при dex.router_mode = graph (решение 84, вариант Б): среди ИСПОЛНИМЫХ маршрутов — лучший.
/// Классика всегда исполнима; графовый маршрут участвует, только если исполним как есть (DexRoute.executable).
/// Неисполнимый граф-маршрут на сделку НЕ берётся — он «лучший сигнал» (карточка, PR 80.5b), а котировкой-на-сделку
/// остаётся лучший исполнимый, поэтому graph-режим никогда не исполняет хуже/меньше классики. Сбой графа — запись в
/// журнал и откат к классике (ценность «всё видно»). Ошибок нет.
pub async fn merge(
    q: &Quoting,
    classic: Quote,
    graph: GatewayResult<Quote>,
    side: Side,
    usdt_dec: u8,
) -> Quote {
    match graph {
        Ok(g) if g.route.as_ref().is_some_and(|r| r.executable) => {
            back(q, &classic).await;
            pick::pick(q, classic, g, side, usdt_dec).await
        }
        // Неисполнимый как есть граф-маршрут: на сделку не берём. Если он ЛУЧШЕ классики — доносим его как signal_route
        // (лучший найденный сигнал для карточки, решение 84 вариант Б); на сделку остаётся классика.
        Ok(g) => {
            back(q, &classic).await;
            let mut out = classic;
            let best = pick::pick(q, out.clone(), g.clone(), side, usdt_dec).await;
            if best.route.as_ref().map(|r| r.mode) == Some(RouteMode::Graph) {
                out.signal_route = g.route;
            }
            out
        }
        Err(e) => {
            failed(q, &e, &classic).await;
            classic
        }
    }
}

/// Запись в журнал «граф-роутер не дал маршрут — котировка по классике» (Warn dex.router_graph). Общая для merge и
/// route_fit.rs merge (решение 294). Принимает: расчёт, ошибку графа. Ошибок нет.
pub async fn failed(q: &Quoting, e: &crate::gateway::errors::GatewayError, classic: &Quote) {
    // Решение 301 (в): брошенный расчёт (срок вышел) — его итог никто не читает, запись журнала не нужна.
    if abandon::is_set() {
        return;
    }
    // Решение 308: «снимка графа нет / отстал» журналирует без спама pools/graph_alarm.rs — не на каждую котировку.
    if e.message.starts_with(graph_read::QUIET) {
        return;
    }
    // Решение 497 (Q9): только при смене причины для монеты (quote/graph_log.rs).
    if !super::graph_log::failure_is_new(
        q.ctx.journal.db().id(),
        &q.ctx.venue().0,
        &classic.asset.ticker,
        &e.message,
    ) {
        return;
    }
    q.ctx
        .log(
            Level::Warn,
            "dex.router_graph",
            format!(
                "граф-роутер не дал маршрут — котировка по классике: {}",
                e.message
            ),
            Some(serde_json::json!({
                "asset": classic.asset,
                "side": classic.side,
                "qty": classic.qty,
                "classic_fillable_qty": classic.fillable_qty,
                "classic_avg_price": classic.avg_price,
                "classic_route_min_block": classic.route.as_ref().map(|r| r.block),
                "classic_route_executable": classic.route.as_ref().map(|r| r.executable),
                // Решение 509 (п. 1): маршрут классики — режим и доли с пулами (семейство, вид, адрес/ссылка пула),
                // чтобы по записи было видно, через какие пулы классика берёт объём, а граф — нет.
                "classic_route_mode": classic.route.as_ref().map(|r| format!("{:?}", r.mode)),
                "classic_route_legs": classic.route.as_ref().map(|r| &r.legs),
            })),
        )
        .await;
}

/// Решение 497 (Q9): граф дал маршрут после записанного отказа — одна запись «граф снова даёт маршрут» (Info
/// dex.router_graph_back). Общая для merge и route_fit.rs merge. Принимает: расчёт, котировку классики (монета). Ошибок нет.
pub async fn back(q: &Quoting, classic: &Quote) {
    if !super::graph_log::recovered(q.ctx.journal.db().id(), &q.ctx.venue().0, &classic.asset.ticker) {
        return;
    }
    q.ctx
        .log(
            Level::Info,
            "dex.router_graph_back",
            format!("граф-роутер снова даёт маршрут: {}", classic.asset.ticker),
            Some(serde_json::json!({ "asset": classic.asset, "side": classic.side })),
        )
        .await;
}

/// Решение 272: то же, что native_ok, с исполнителем v2 — пул на стороне BNB годится и шагом исполнителя (exec/native_exec.rs::edge_ok);
/// исполнитель v1 или не сверен — ровно native_ok. Принимает: окружение, монету (обёртку), путь. Ошибок нет.
pub fn native_ok_at(ctx: &Ctx, coin: Address, path: &RoutePath) -> bool {
    path.steps.iter().all(|s| {
        let touches = s.token_in == coin || s.token_out == coin;
        !touches || native_exec::edge_ok(ctx, s.edge.entry.pool.kind, s.edge.entry.family)
    })
}

/// Решение 62: путь не маршрутизирует нативную монету `coin` (BNB) через V4 / Infinity — все хопы, касающиеся монеты,
/// только V2 / V3 (native::pool_ok). Ошибок нет.
pub fn native_ok(coin: Address, path: &RoutePath) -> bool {
    path.steps.iter().all(|s| {
        let touches = s.token_in == coin || s.token_out == coin;
        !touches || native::pool_ok(s.edge.entry.pool.kind)
    })
}
