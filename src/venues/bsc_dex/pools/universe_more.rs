//! Файл: venues/bsc_dex/pools/universe_more.rs
//! Что делает: решение 563 (этап 2г DEX ↔ DEX, 4.1.1 проекта) — волна 3 прохода вселенной: виды, у которых нет события
//! создания пула с монетами и нет перечисления фабрики, — свой источник у каждого (таблица покрытия видов — docs/TASKS.md,
//! этап 2г):
//! - Aqua — история Shipped/Pushed реестра и открытые программы (universe_aqua.rs);
//! - Ambient — ключи индексатора GraphCache, подтверждённые queryPoolParams (universe_ambient.rs);
//! - PMM Elfomo / BaiBai / LunarBase и WooFi — единственный контракт из настроек DEX (universe_pmm.rs);
//! - Fluid DEX T1 — перечисление фабрики totalDexes/getDexAddress (universe_fluid.rs);
//! - прочие виды, которые рынок ищет вопросом по паре «монета × хаб» или своим справочником (universe_asks.rs); решение
//!   579, этап 3 (pg 4): виды «вопрос по паре» — и все пары монет компоненты с бюджетом блоков (universe_allpairs.rs).
//!
//! Сбой одного вида не останавливает волну: причина — в журнал dex.universe, следующий вид идёт дальше (как фабрика без
//! allPairsLength в волне 2). Найденное — в SQLite (universe_store) и куском в канал найденного (предотбор и
//! подключение — universe_live.rs); ход — в состояние службы (экран).
//! Кто вызывает: pools/universe_waves.rs.
//! От чего зависит: ctx.rs, parts_universe.rs, pools/{universe_aqua, universe_ambient, universe_pmm, universe_fluid,
//! universe_asks, universe_store, families}.rs.
//! Настройки: через вызываемые; dex.multicall3, dex_dex.universe_batch, dex_dex.pairs_blocks_per_pass [bsc_dex].

use alloy_primitives::Address;
use tokio::sync::mpsc;

use crate::gateway::errors::GatewayResult;
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;
use super::families;
use super::universe_store::{self as store, SRC_ENUM, UniPool};
use super::universe_waves::Cfg;

/// Сохраняет и отдаёт найденное вида `id`, отмечает ход. Возвращает: число строк. Ошибки: база.
async fn take(ctx: &Ctx, u: &Universe, id: &str, rows: Vec<UniPool>, found: &mpsc::Sender<Vec<UniPool>>) -> GatewayResult<usize> {
    let n = rows.len();
    store::save_pools(ctx, &rows).await?;
    if n > 0 {
        let _ = found.send(rows).await;
    }
    u.note(|s| super::universe_waves::progress(s, id, SRC_ENUM, n, n as u64, None));
    Ok(n)
}

/// Сбой вида — в журнал (волна идёт дальше). Ошибок нет.
async fn skip(ctx: &Ctx, id: &str, why: &str) {
    let msg = format!("вселенная DEX ↔ DEX: {id}: источник вида не прочитан: {why}");
    ctx.log(Level::Info, super::universe::KIND, msg, None).await;
}

/// Волна 3 (см. шапку). Принимает: окружение служб, вселенную, настройки прохода, хабы, V2-виды без allPairsLength
/// (волна 2), блок головы, канал найденного. Возвращает: число найденных строк. Ошибки: база (сбой узла у вида — в
/// журнал, не ошибка волны).
pub async fn run(ctx: &Ctx, u: &Universe, cfg: &Cfg, hubs: &[Address], no_enum: &[String], head: u64, found: &mpsc::Sender<Vec<UniPool>>) -> GatewayResult<usize> {
    let mc = (cfg.mc, cfg.batch as usize);
    // Решение 579, этап 3 (pg 4): монеты компоненты — токены вселенной, хабы и касса (place_cash.rs).
    let cash: Vec<Address> = super::super::place_cash::of(ctx.place.id).held().into_keys().collect();
    let mut coins: Vec<Address> = u.tokens.all().into_iter().map(|t| t.address).chain(hubs.iter().copied()).chain(cash.iter().copied()).collect();
    coins.sort();
    coins.dedup();
    let mut n = 0;
    for f in families::all(ctx).into_iter().filter(|f| families::classify(ctx, f.id).is_ok()) {
        let got = if f.variant.aqua() {
            super::universe_aqua::find(ctx, f).await
        } else if f.variant.ambient() {
            super::universe_ambient::find(ctx, f).await
        } else if super::universe_pmm::handles(f) {
            super::universe_pmm::find(ctx, mc, f, &coins, head).await
        } else if super::books::universe::handles(f) {
            super::books::universe::find(ctx, f, head).await
        } else if super::universe_fluid::handles(f) {
            super::universe_fluid::find(ctx, mc, f, head).await
        } else {
            continue;
        };
        match got {
            Ok(rows) => n += take(ctx, u, f.id, rows, found).await?,
            Err(e) => skip(ctx, f.id, &e.message).await,
        }
    }
    // Вопросы по паре — по одному виду gap (сбой — только этого вида); справочники видов рынка — отдельно.
    let budget = ctx.int("dex_dex.pairs_blocks_per_pass").ok();
    let first: Vec<Address> = cash.iter().chain(hubs).copied().collect();
    let all = super::universe_allpairs::order(&coins, &first);
    for f in families::all(ctx).into_iter().filter(|f| super::universe_asks::gap(f, no_enum) && families::classify(ctx, f.id).is_ok()) {
        match super::universe_asks::find(ctx, mc, f, &coins, hubs, head).await {
            Ok(rows) => n += take(ctx, u, f.id, rows, found).await?,
            Err(e) => skip(ctx, f.id, &e.message).await,
        }
        // Решение 579, этап 3 (pg 4, суд Б1): все пары монет — бюджетом блоков за проход (universe_allpairs.rs).
        let Some(b) = budget else { continue };
        match super::universe_allpairs::pass(ctx, mc, (f, &all, hubs), (b, head), found).await {
            Ok((k, at, total)) => {
                n += k;
                u.note(|s| super::universe_allpairs::note(s, f.id, all.len(), (at, total)));
            }
            Err(e) => skip(ctx, f.id, &e.message).await,
        }
    }
    match super::universe_asks::dirs(ctx, mc.1, &coins, hubs, head).await {
        Ok(rows) => n += take(ctx, u, "справочники", rows, found).await?,
        Err(e) => skip(ctx, "справочники", &e.message).await,
    }
    Ok(n)
}
