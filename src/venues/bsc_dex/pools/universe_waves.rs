//! Файл: venues/bsc_dex/pools/universe_waves.rs
//! Что делает: решение 563 (этап 2 DEX ↔ DEX, 4.1.1 проекта «порядок волн») — волны вселенной пулов одним проходом,
//! окружением служб (своя очередь, уступка узла рынку):
//! 1. импорт (волна 1) — состояние источника (universe_import.rs): источника нет — причина NO_SOURCE в журнал
//!    dex.universe и в состояние службы (экран); есть — пулы источника в SQLite;
//! 2. волна 0 — пары хабов H (расчётная монета рынка, dex.native_wrapped, резервы Aave из dex_dex.lenders — Н9: не все
//!    токены кредиторов) у каждой V2-фабрики getPair;
//! 3. волна 2 — перечисление allPairs V2-фабрик кусками dex_dex.universe_batch от места чтения (перезапуск продолжает);
//!    волна 2б (этап 2в) — прочие фабрики функцией перечисления, что ответила на узле (universe_registry.rs), и пулы
//!    списков dex.stable_pools (все пары пула);
//!
//! 3б. волна 3 (этап 2г) — виды, которые рынок находит своими справочниками и вопросами по паре: Ambient, Aqua, PMM,
//!    WooFi и прочие (universe_more.rs);
//! 4. хвост своим узлом — события создания всех видов с токенами в событии (universe_tail.rs: V2, V3, Algebra, V4,
//!    Infinity и др.; этап 2в — и особые виды: universe_special.rs).
//!
//! Найденное — в SQLite (universe_store.rs) и куском в канал найденного (этап 2б): предотбор по ликвидности и
//! подключение к слушателям вселенной — universe_live.rs (universe_screen, universe_attach). Волна 0 идёт первой:
//! пулы хабов дают курсы предотбору (якорь = 1 — Prices::anchor в начале прохода). Конец прохода — пустой кусок
//! (повторная оценка не оценённых).
//! Кто вызывает: pools/universe.rs.
//! От чего зависит: ctx.rs, parts_universe.rs (Universe), pools/{universe_enum, universe_tail, universe_import,
//! universe_store, families}.rs; tokio mpsc (канал найденного — universe_live.rs).
//! Настройки: dex_dex.universe_batch, dex_dex.lenders, dex.native_wrapped, dex.multicall3 [bsc_dex]; dex.factory [DEX].

use std::sync::Arc;

use alloy_primitives::Address;
use tokio::sync::{Notify, mpsc};

use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;
use super::families::{self, Proto};
use super::universe_store::{self as store, SRC_ENUM, UniPool};
use super::{universe_enum as en, universe_import, universe_registry, universe_tail};

/// Настройки прохода (прочитаны при старте службы).
pub struct Cfg {
    pub mc: Address,
    pub batch: u64,
}

/// Фабрики подключённых DEX вида `want` (id DEX, адрес dex.factory). DEX без адреса фабрики пропускается. Ошибок нет.
pub fn factories(ctx: &Ctx, want: &dyn Fn(Proto) -> bool) -> Vec<(String, Address)> {
    families::all(ctx)
        .into_iter()
        .filter(|f| want(f.proto))
        .filter_map(|f| Some((f.id.to_string(), ctx.dex_addr("dex.factory", f.id).ok()?)))
        .collect()
}

/// Адреса пулов Aave V3 из строк dex_dex.lenders («aave_v3 адрес»). Не задана — пусто. Ошибок нет.
pub fn aave_pools(ctx: &Ctx) -> Vec<Address> {
    let lines = ctx.settings.list("dex_dex.lenders", ctx.at()).unwrap_or_default();
    lines
        .iter()
        .filter_map(|l| {
            let mut w = l.split_whitespace();
            (w.next()? == "aave_v3").then_some(())?;
            w.next()?.parse().ok()
        })
        .collect()
}

/// Один проход волн (см. шапку); найденное — в канал `found`. Ошибки: узел, база — проход прерывается с причиной
/// (место чтения сохранено).
pub async fn run(ctx: &Ctx, u: &Universe, cfg: &Cfg, kick: &Arc<Notify>, found: &mpsc::Sender<Vec<UniPool>>) -> GatewayResult<()> {
    let import = universe_import::state(ctx);
    if let Err(why) = &import {
        ctx.log(Level::Warn, "dex.universe", why.to_string(), None).await;
    }
    u.note(|s| s.import = Some(import.clone().unwrap_or_else(|w| w.to_string())));
    let v2 = factories(ctx, &|p| p == Proto::V2);
    // Якорь предотбора: расчётная монета вселенной — курс 1.
    if let Ok(a) = u.tokens.usdt(ctx) {
        u.prices.anchor(a);
    }
    let head: u64 = super::super::node::rpc::call::<alloy_primitives::U64>(ctx, "eth_blockNumber", serde_json::json!([]))
        .await?
        .to();
    // Волна 0: хабы (Н9 — ограниченное множество).
    let mut hubs: Vec<Address> = Vec::new();
    for pool in aave_pools(ctx) {
        hubs.extend(en::aave_reserves(ctx, pool).await?);
    }
    hubs.extend(ctx.addr("dex.native_wrapped").ok());
    hubs.extend(u.tokens.usdt(ctx).ok());
    hubs.sort();
    hubs.dedup();
    for (id, f) in &v2 {
        let got = en::hub_pairs(ctx, cfg.mc, id, *f, &hubs, head).await?;
        store::save_pools(ctx, &got).await?;
        if !got.is_empty() {
            wake(u, kick);
            let _ = found.send(got).await;
        }
    }
    // Волна 2: перечисление по состоянию. V2-виды без allPairsLength — волне 3 (universe_asks.rs).
    let mut no_enum: Vec<String> = Vec::new();
    for (id, f) in &v2 {
        // Этап 2в: фабрика вида V2 без allPairsLength (Balancer V1, Bancor и др. — вид V2 с особым вариантом) не
        // останавливает проход — пропуск с причиной в журнал (следующий проход спросит снова).
        let total = match en::pairs_len(ctx, *f).await {
            Ok(n) => n,
            Err(e) => {
                ctx.log(Level::Info, "dex.universe", format!("вселенная DEX ↔ DEX: {id}: allPairsLength: {}", e.message), None).await;
                no_enum.push(id.clone());
                continue;
            }
        };
        let mut at = store::last(ctx, id, SRC_ENUM).await?.unwrap_or(0);
        while at < total {
            let n = cfg.batch.min(total - at);
            let step = en::step(ctx, cfg.mc, id, *f, at, n, head).await?;
            // Этап 2г: пары Ring — пары обёрток, переводятся на исходные монеты (universe_ring.rs); прочие — как есть.
            let rows = super::universe_ring::fix(ctx, (cfg.mc, cfg.batch as usize), id, step.live).await?;
            store::save_pools(ctx, &rows).await?;
            if !rows.is_empty() {
                let _ = found.send(rows.clone()).await;
            }
            at += step.seen;
            store::set_last(ctx, id, SRC_ENUM, at).await?;
            let live = rows.len();
            u.note(|s| progress(s, id, SRC_ENUM, live, at, Some(total)));
            if live > 0 {
                wake(u, kick);
            }
        }
    }
    // Волна 2б (этап 2в): прочие фабрики — перечисление функцией, что ответила на узле (universe_registry.rs).
    for (id, fac) in factories(ctx, &|p| p != Proto::V2) {
        let Ok(f) = families::classify(ctx, &id) else { continue };
        let Some((form, total)) = universe_registry::probe(ctx, cfg.mc, fac).await? else { continue };
        let mut at = store::last(ctx, &id, SRC_ENUM).await?.unwrap_or(0);
        while at < total {
            let n = cfg.batch.min(total - at);
            let got = universe_registry::step(ctx, (cfg.mc, cfg.batch as usize), f, fac, form, (at, n), head).await?;
            store::save_pools(ctx, &got).await?;
            let k = got.len();
            if k > 0 {
                let _ = found.send(got).await;
                wake(u, kick);
            }
            at += n;
            store::set_last(ctx, &id, SRC_ENUM, at).await?;
            u.note(|s| progress(s, &id, SRC_ENUM, k, at, Some(total)));
        }
    }
    // Этап 2в: пулы списков dex.stable_pools (виды без событий и фабрик — 4.1.1), все пары пула; заметки списка — у
    // рынка (factory_scan.rs).
    let listed = super::stable_list::listed(ctx).0;
    for part in listed.chunks(cfg.batch.max(1) as usize) {
        let list: Vec<(&super::families::Family, Address)> = part.iter().map(|(f, p)| (*f, *p)).collect();
        let got = universe_registry::with_tokens(ctx, (cfg.mc, cfg.batch as usize), &list, SRC_ENUM, head).await?;
        store::save_pools(ctx, &got).await?;
        if !got.is_empty() {
            let _ = found.send(got).await;
            wake(u, kick);
        }
    }
    // Волна 3 (этап 2г): виды без событий создания и перечисления — источники рынка (universe_more.rs).
    if super::universe_more::run(ctx, u, cfg, &hubs, &no_enum, head, found).await? > 0 {
        wake(u, kick);
    }
    // Хвост своим узлом: события создания всех видов с токенами в событии.
    let tail = universe_tail::TAIL_KEY;
    let got = universe_tail::run(ctx, &hubs, &universe_tail::sources(ctx), found).await?;
    let at = store::last(ctx, tail, super::universe_store::SRC_TAIL).await?.unwrap_or(0);
    u.note(|s| progress(s, tail, super::universe_store::SRC_TAIL, got, at, None));
    Ok(())
}

/// Ход по (вид, источник) в состоянии службы: найдено (накопительно), место, всего. Ошибок нет.
pub(super) fn progress(s: &mut super::super::parts_universe::UniStatus, id: &str, src: &str, n: usize, at: u64, total: Option<u64>) {
    match s.found.iter_mut().find(|f| f.0 == id && f.1 == src) {
        Some(f) => {
            f.2 += n;
            f.3 = at;
            f.4 = total;
        }
        None => s.found.push((id.to_string(), src.to_string(), n, at, total)),
    }
}

/// Толчок задачи циклов — только когда циклы считаются на вселенной (universe_kick.rs: в экземпляре с биржами до этапа 5
/// проход идёт по рыночному графу). Ошибок нет.
fn wake(u: &Universe, kick: &Notify) {
    if u.own.load(std::sync::atomic::Ordering::Acquire) {
        kick.notify_one();
    }
}
