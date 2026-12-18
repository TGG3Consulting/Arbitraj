//! Файл: venues/bsc_dex/pools/universe_wave2.rs
//! Что делает: решение 563 (этап 2г DEX ↔ DEX, суд С-2г-1: «сбой Ring и любого вида в волне 2 не прерывает проход —
//! изоляция по видам, как в волне 3») — шаги волн 0, 2 и 2б прохода вселенной ПО ОДНОМУ ВИДУ (одной фабрике):
//! - hubs — пары хабов фабрики V2 (getPair);
//! - v2 — перечисление allPairs фабрики V2 от места чтения (у Ring — перевод пар обёрток на исходные монеты,
//!   universe_ring.rs); нет allPairsLength — «перечисления нет» (вид уходит в волну 3);
//! - other — перечисление фабрики не вида V2 функцией, что ответила на узле (universe_registry.rs).
//!
//! Ошибка вида (узел, ответ) возвращается вызывающему: universe_waves.rs пишет её в журнал (Fails::note), идёт к
//! следующему виду, а в конце прохода отдаёт первую ошибку — проход повторится через dex.verify_retry_s с места чтения
//! (uni_last), прочитанное не теряется.
//! Кто вызывает: pools/universe_waves.rs.
//! От чего зависит: ctx.rs, parts_universe.rs, pools/{universe_enum, universe_registry, universe_ring, universe_store,
//! families}.rs.
//! Настройки: dex_dex.universe_batch, dex.multicall3 [bsc_dex]; dex.factory [DEX].

use alloy_primitives::Address;
use tokio::sync::{Notify, mpsc};

use crate::gateway::errors::{GatewayError, GatewayResult};
use crate::storage::journal::Level;

use super::super::ctx::Ctx;
use super::super::parts_universe::Universe;
use super::families::Family;
use super::universe_enum as en;
use super::universe_registry;
use super::universe_store::{self as store, SRC_ENUM, UniPool};
use super::universe_waves::{Cfg, progress, wake};

/// Первая ошибка прохода (остальные — в журнал). Ошибок нет.
#[derive(Default)]
pub struct Fails(pub Option<GatewayError>);

impl Fails {
    /// Ошибка вида `id`: в журнал dex.universe, первая — запоминается (проход идёт дальше). Ошибок нет.
    pub async fn note(&mut self, ctx: &Ctx, id: &str, e: GatewayError) {
        let msg = format!("вселенная DEX ↔ DEX: {id}: вид пропущен до следующего прохода: {}", e.message);
        ctx.log(Level::Warn, super::universe::KIND, msg, None).await;
        self.0.get_or_insert(e);
    }
}

/// Сохраняет и отдаёт найденное. Ошибки: база.
async fn take(ctx: &Ctx, u: &Universe, kick: &Notify, rows: Vec<UniPool>, found: &mpsc::Sender<Vec<UniPool>>) -> GatewayResult<()> {
    store::save_pools(ctx, &rows).await?;
    if !rows.is_empty() {
        wake(u, kick);
        let _ = found.send(rows).await;
    }
    Ok(())
}

/// Волна 0 по фабрике V2: пары хабов. Ошибки: узел, база.
pub async fn hubs(ctx: &Ctx, u: &Universe, cfg: &Cfg, (id, f): (&str, Address), hubs: &[Address], head: u64, (found, kick): (&mpsc::Sender<Vec<UniPool>>, &Notify)) -> GatewayResult<()> {
    let got = en::hub_pairs(ctx, cfg.mc, id, f, hubs, head).await?;
    take(ctx, u, kick, got, found).await
}

/// Волна 2 по фабрике V2 (см. шапку). Возвращает: false — у фабрики нет allPairsLength (вид — в волну 3). Ошибки: узел,
/// база (место чтения сохранено по прочитанным кускам).
pub async fn v2(ctx: &Ctx, u: &Universe, cfg: &Cfg, (id, f): (&str, Address), head: u64, found: &mpsc::Sender<Vec<UniPool>>, kick: &Notify) -> GatewayResult<bool> {
    // Этап 2в: фабрика вида V2 без allPairsLength (Balancer V1, Bancor и др.) — пропуск с причиной в журнал.
    let total = match en::pairs_len(ctx, f).await {
        Ok(n) => n,
        Err(e) => {
            ctx.log(Level::Info, super::universe::KIND, format!("вселенная DEX ↔ DEX: {id}: allPairsLength: {}", e.message), None).await;
            return Ok(false);
        }
    };
    let mut at = store::last(ctx, id, SRC_ENUM).await?.unwrap_or(0);
    while at < total {
        let n = cfg.batch.min(total - at);
        let step = en::step(ctx, cfg.mc, id, f, at, n, head).await?;
        // Этап 2г: пары Ring — пары обёрток, переводятся на исходные монеты (universe_ring.rs); прочие — как есть.
        let rows = super::universe_ring::fix(ctx, (cfg.mc, cfg.batch as usize), id, step.live).await?;
        let live = rows.len();
        take(ctx, u, kick, rows, found).await?;
        at += step.seen;
        store::set_last(ctx, id, SRC_ENUM, at).await?;
        u.note(|s| progress(s, id, SRC_ENUM, live, at, Some(total)));
    }
    Ok(true)
}

/// Волна 2б по фабрике не вида V2 (см. шапку). Ошибки: узел, база.
pub async fn other(ctx: &Ctx, u: &Universe, cfg: &Cfg, (f, fac): (&Family, Address), head: u64, found: &mpsc::Sender<Vec<UniPool>>, kick: &Notify) -> GatewayResult<()> {
    let id = f.id;
    let Some((form, total)) = universe_registry::probe(ctx, cfg.mc, fac).await? else { return Ok(()) };
    let mut at = store::last(ctx, id, SRC_ENUM).await?.unwrap_or(0);
    while at < total {
        let n = cfg.batch.min(total - at);
        let got = universe_registry::step(ctx, (cfg.mc, cfg.batch as usize), f, fac, form, (at, n), head).await?;
        let k = got.len();
        take(ctx, u, kick, got, found).await?;
        at += n;
        store::set_last(ctx, id, SRC_ENUM, at).await?;
        u.note(|s| progress(s, id, SRC_ENUM, k, at, Some(total)));
    }
    Ok(())
}
