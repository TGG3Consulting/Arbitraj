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
//! Суд С-2г-1: шаги волн 0/2/2б по одному виду — universe_wave2.rs; сбой вида не прерывает проход (журнал, следующий
//! вид), первая ошибка возвращается в конце прохода (повтор с места чтения).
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
use super::universe_wave2::{self as w2, Fails};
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
    if let Ok(a) = u.tokens.pin_anchor(ctx).usdt(ctx) {
        u.prices.anchor(a);
    }
    let head: u64 = super::super::node::rpc::call::<alloy_primitives::U64>(ctx, "eth_blockNumber", serde_json::json!([]))
        .await?
        .to();
    // Суд С-2г-1: сбой вида (фабрики, списка, волны 3, хвоста) не прерывает проход — в журнал (Fails), дальше; в конце
    // прохода — первая ошибка (повтор через dex.verify_retry_s с места чтения, universe.rs passes).
    let mut fails = Fails::default();
    // Волна 0: хабы (Н9 — ограниченное множество).
    let mut hubs: Vec<Address> = Vec::new();
    for pool in aave_pools(ctx) {
        match en::aave_reserves(ctx, pool).await {
            Ok(r) => hubs.extend(r),
            Err(e) => fails.note(ctx, "dex_dex.lenders", e).await,
        }
    }
    hubs.extend(ctx.addr("dex.native_wrapped").ok());
    hubs.extend(u.tokens.pin_anchor(ctx).usdt(ctx).ok());
    hubs.sort();
    hubs.dedup();
    super::super::quote::bases_liquid::remember_hubs(ctx.place.id, &hubs); // Решение 579, этап 3: ликвидные монеты.
    for (id, f) in &v2 {
        if let Err(e) = w2::hubs(ctx, u, cfg, (id.as_str(), *f), &hubs, head, (found, &**kick)).await {
            fails.note(ctx, id, e).await;
        }
    }
    // Волна 2: перечисление по состоянию. V2-виды без allPairsLength — волне 3 (universe_asks.rs).
    let mut no_enum: Vec<String> = Vec::new();
    for (id, f) in &v2 {
        match w2::v2(ctx, u, cfg, (id.as_str(), *f), head, found, kick).await {
            Ok(true) => {}
            Ok(false) => no_enum.push(id.clone()),
            Err(e) => fails.note(ctx, id, e).await,
        }
    }
    // Волна 2б (этап 2в): прочие фабрики — перечисление функцией, что ответила на узле (universe_registry.rs).
    for (id, fac) in factories(ctx, &|p| p != Proto::V2) {
        let Ok(f) = families::classify(ctx, &id) else { continue };
        if let Err(e) = w2::other(ctx, u, cfg, (f, fac), head, found, kick).await {
            fails.note(ctx, &id, e).await;
        }
    }
    // Этап 2в: пулы списков dex.stable_pools (виды без событий и фабрик — 4.1.1), все пары пула; заметки списка — у
    // рынка (factory_scan.rs).
    let listed = super::stable_list::listed(ctx).0;
    for part in listed.chunks(cfg.batch.max(1) as usize) {
        let list: Vec<(&super::families::Family, Address)> = part.iter().map(|(f, p)| (*f, *p)).collect();
        match universe_registry::with_tokens(ctx, (cfg.mc, cfg.batch as usize), &list, SRC_ENUM, head).await {
            Ok(got) if !got.is_empty() => {
                if let Err(e) = store::save_pools(ctx, &got).await {
                    fails.note(ctx, "dex.stable_pools", e).await;
                }
                let _ = found.send(got).await;
                wake(u, kick);
            }
            Ok(_) => {}
            Err(e) => fails.note(ctx, "dex.stable_pools", e).await,
        }
    }
    // Волна 3 (этап 2г): виды без событий создания и перечисления — источники рынка (universe_more.rs).
    match super::universe_more::run(ctx, u, cfg, &hubs, &no_enum, head, found).await {
        Ok(n) if n > 0 => wake(u, kick),
        Ok(_) => {}
        Err(e) => fails.note(ctx, "волна 3", e).await,
    }
    // Хвост своим узлом: события создания всех видов с токенами в событии.
    let tail = universe_tail::TAIL_KEY;
    match universe_tail::run(ctx, &hubs, &universe_tail::sources(ctx), found).await {
        Ok(got) => {
            let at = store::last(ctx, tail, super::universe_store::SRC_TAIL).await?.unwrap_or(0);
            u.note(|s| progress(s, tail, super::universe_store::SRC_TAIL, got, at, None));
        }
        Err(e) => fails.note(ctx, tail, e).await,
    }
    fails.0.map_or(Ok(()), Err)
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
pub(super) fn wake(u: &Universe, kick: &Notify) {
    if u.own.load(std::sync::atomic::Ordering::Acquire) {
        kick.notify_one();
    }
}
