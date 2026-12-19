//! Файл: venues/bsc_dex/pools/universe_asks.rs
//! Что делает: решение 563 (этап 2г DEX ↔ DEX, 4.1.1 проекта) — пулы видов, которые рынок находит ТОЛЬКО вопросом к
//! реестру по паре или своим справочником вида (factory_scan.rs), а у вселенной для них нет ни события создания, ни
//! перечисления. Тем же кодом рынка, без копий разбора:
//! 1. вопросы по паре — factory_calls::plan (вопрос вида и данные вызова — factory_ask.rs encode_q, разбор — decode_q,
//!    как factory_scan.rs sort) только для видов без своего источника вселенной (gap): V2-вид, у фабрики которого нет
//!    allPairsLength (волна 2 его пропустила: Mooniswap pools(a, b), Rubicon getBestOffer, Antfarm / Bundles
//!    getPair(a, b, fee), BunnySwap pair(), Mint Club tokenBond, Uniswap V1 getExchange, Stabull getCurve, EulerSwap
//!    poolsByPair, Umbrae getAllPairs и др.), iZiSwap / Biswap V3 без подписки NewPool (pool(a, b, fee));
//! 2. справочники видов рынка с той же подписью (монеты, встречные): Fluid DEX Lite, Brokerbot (Aktionariat), Temple,
//!    Lambda PropAMM, Integral SIZE, Pendle, Surge, DefiPlaza, Dagrow, Metric OMM (перечисление фабрики).
//!
//! Суд С-2г-1 Б2: план вопросов строится только по одному виду gap за раз (factory_calls::plan_only), монеты — кусками
//! dex_dex.universe_batch, построение плана — в spawn_blocking под местом яруса Background (gateway/cpu_budget.rs).
//! Пары — решение 579, этап 3 (pg 4): ВСЕ пары монет компоненты (токены вселенной, хабы волны 0, касса) блоками с
//! местом чтения в SQLite (find); прежде — только «монета × хаб». Справочники видов (п. 2) — по-прежнему «монета × хаб».
//! Строки — в порядке рынка «монета, встречный» (проверки рынка различают стороны); пул с несколькими парами или ключ не
//! адрес — UniPool.cand (без предотбора), иначе — предотбор по balanceOf пула (universe_screen.rs).
//! Кто вызывает: pools/universe_more.rs.
//! От чего зависит: ctx.rs, directory/gt_parse.rs (IndexedPool), pools/{factory_calls, factory_ask, woo_quote,
//! stable_list (Extra), families, universe_enum, universe_store} и справочники видов (см. п. 2).
//! Настройки: через вызываемые — как у поиска по фабрикам рынка (dex.factory, dex.v3_fee_tiers, dex.load_batch и др.).

use std::collections::{HashMap, HashSet};

use alloy_primitives::Address;

use crate::gateway::cpu_budget::{self, Tier};
use crate::gateway::errors::{ErrorCode, GatewayResult};

use super::super::ctx::Ctx;
use super::super::directory::gt_parse::IndexedPool;
use super::factory_ask::decode_q;
use super::factory_calls::Plan;
use super::families::{Family, Proto};
use super::family_variant::Variant;
use super::stable_list::Extra;
use super::universe_enum::chunked;
use super::universe_store::{self as store, SRC_ENUM, UniPool};
use super::woo_quote::WooQuotes;

/// Вид без своего источника вселенной, которого рынок ищет вопросом по паре (см. шапку). `no_enum` — id V2-видов, у
/// фабрики которых волна 2 не получила allPairsLength. Ошибок нет.
pub fn gap(f: &Family, no_enum: &[String]) -> bool {
    match f.proto {
        Proto::IziSwap | Proto::BiswapV3 => f.variant != Variant::IziModules,
        Proto::V2 => no_enum.iter().any(|id| id == f.id) && !super::universe_special::handles(f),
        _ => false,
    }
}

/// Строки вселенной из найденного рынком (чистая функция): порядок «монета, встречный»; ключ не адрес или адрес с
/// несколькими парами — cand. Ошибок нет.
pub fn rows(found: &[IndexedPool], block: u64) -> Vec<UniPool> {
    let mut pairs: HashMap<(&str, &str), HashSet<(Address, Address)>> = HashMap::new();
    for p in found {
        let (a, b) = super::discover::sorted(p.base, p.quote);
        pairs.entry((p.dex_id.as_str(), p.pool.as_str())).or_default().insert((a, b));
    }
    let mut seen = HashSet::new();
    found
        .iter()
        .filter(|p| p.base != p.quote && seen.insert((p.dex_id.clone(), p.pool.clone(), super::discover::sorted(p.base, p.quote))))
        .map(|p| {
            let addr = p.pool.parse::<Address>().ok();
            let shared = pairs.get(&(p.dex_id.as_str(), p.pool.as_str())).is_some_and(|s| s.len() > 1);
            let address = addr.or_else(|| p.pool.get(..42).and_then(|s| s.parse().ok())).unwrap_or_default();
            UniPool {
                family: p.dex_id.clone(),
                address,
                token0: p.base,
                token1: p.quote,
                source: SRC_ENUM.into(),
                block,
                live: true,
                id: None,
                multi: shared,
                cand: (addr.is_none() || shared).then(|| p.pool.clone()),
            }
        })
        .collect()
}

/// Найденное справочниками видов рынка (п. 2 шапки) по монетам `coins` и встречным `quotes`. Ошибок нет (заметки и
/// неответы справочников — у рынка; здесь — только найденное). Справочник сам берёт только свои виды (families::all).
async fn directories(ctx: &Ctx, coins: &HashMap<Address, String>, quotes: &[Address], size: usize) -> Vec<IndexedPool> {
    let mut x = Extra::default();
    Box::pin(super::fluid_lite_directory::scan(ctx, coins, quotes, &mut x)).await;
    let mut all: Vec<Extra> = vec![x];
    all.push(super::brokerbot_directory::scan(ctx, coins, quotes));
    all.push(Box::pin(super::temple_directory::scan(ctx, coins, quotes)).await);
    all.push(super::prop_venue::directory(ctx, coins, quotes));
    all.push(Box::pin(super::integral_directory::scan(ctx, coins, quotes)).await);
    all.push(super::pendle::scan(ctx, coins, quotes));
    all.push(super::surge::scan(ctx, coins, quotes));
    all.push(Box::pin(super::defiplaza::scan(ctx, coins, quotes)).await);
    all.push(Box::pin(super::dagrow::scan(ctx, coins, quotes)).await);
    all.push(super::metric_list::scan(ctx, coins, quotes, size).await);
    all.into_iter().flat_map(|e| e.found.into_values().flatten()).collect()
}

/// План вопросов куска монет `part` × встречные `hubs` (579 эт. 3 — кусок монет компоненты) ТОЛЬКО вида `id` (суд С-2г-1 Б2): factory_calls::plan_only — в отдельном
/// потоке (spawn_blocking) под местом яруса Background предела счёта (gateway/cpu_budget.rs, как разбор последователя
/// ленты node/receipts_follow.rs), не на рабочих потоках tokio. Ошибки: настройки плана; поток упал — Internal.
async fn plan_part(ctx: &Ctx, part: &[Address], hubs: &[Address], woo: &WooQuotes, id: &str) -> GatewayResult<Plan> {
    let permit = match cpu_budget::limits(&ctx.settings) {
        Some(lim) => Some(cpu_budget::acquire(lim, Tier::Background).await),
        None => None,
    };
    let (c, part, hubs, woo, id) = (ctx.clone(), part.to_vec(), hubs.to_vec(), woo.clone(), id.to_string());
    tokio::task::spawn_blocking(move || {
        let _held = permit;
        super::factory_calls::plan_only(&c, &part, &hubs, &woo, &|f: &Family| f.id == id)
    })
    .await
    .map_err(|e| ctx.err(ErrorCode::Internal, format!("вселенная DEX ↔ DEX: план вопросов по паре: {e}")))?
}

/// Решение 579, этап 3 (pg 4): источник строки — пара без хаба, найденная вопросом «все пары монет компоненты»; по нему
/// пул помечается «впервые подключён этапом 3» (universe_attach.rs → quote/depth_gate.rs mark — гейт глубины). Записи
/// старых версий источник читают как строку (откат читает запись — схемы нет).
pub const SRC_PAIRS: &str = "pairs";

/// Вопросы по паре одного вида `f` (gap — проверяет вызывающий; см. шапку). Решение 579, этап 3 (pg 4): пары — ВСЕ пары
/// монет компоненты (монеты вселенной, хабы, касса — собирает universe_more.rs), не только «монета × хаб»: блоки «кусок
/// i × кусок j» (j ≥ i) кусками dex_dex.universe_batch, на блок — план только этого вида (plan_part), ответы пачками
/// очереди служб, разбор decode_q. Найденное блока — сразу в SQLite и в канал найденного, затем место блока в uni_last
/// (вид, «pairs»): после перезапуска проход продолжается с места; проход окончен — место 0 (следующий проход — снова все
/// пары; монеты отсортированы, новая монета сдвигает блоки — блок может пройти дважды или ждать следующего прохода).
/// Строка пары без хаба — источник SRC_PAIRS. Сбой — только этого вида (universe_more.rs). Принимает: окружение служб,
/// (Multicall3, пачка), вид, монеты, хабы, блок, канал найденного. Возвращает: число строк. Ошибки: узел, база,
/// настройки плана.
pub async fn find(
    ctx: &Ctx,
    (mc, batch): (Address, usize),
    (f, coins, hubs): (&'static Family, &[Address], &[Address]),
    block: u64,
    out: &tokio::sync::mpsc::Sender<Vec<UniPool>>,
) -> GatewayResult<usize> {
    let size = super::load_batch::batch(ctx)?;
    let woo: WooQuotes = if f.proto == Proto::WooPP { super::woo_quote::read(ctx, size).await.0 } else { WooQuotes::default() };
    let parts: Vec<&[Address]> = coins.chunks(batch.max(1)).collect();
    let from = store::last(ctx, f.id, SRC_PAIRS).await?.unwrap_or(0);
    let (mut k, mut n) = (0u64, 0usize);
    for i in 0..parts.len() {
        for j in i..parts.len() {
            k += 1;
            if k <= from {
                continue;
            }
            let plan = plan_part(ctx, parts[i], parts[j], &woo, f.id).await?;
            let got = chunked(ctx, mc, batch, &plan.calls).await?;
            let mut found = Vec::new();
            for (ask, a) in plan.asks.iter().zip(&got) {
                let Some(pools) = a.as_ref().ok().and_then(|b| decode_q(ask.q, b).ok()) else { continue };
                found.extend(pools.into_iter().map(|p| IndexedPool {
                    dex_id: ask.family.id.to_string(),
                    pool: format!("{p:#x}"),
                    base: ask.coin,
                    quote: ask.quote,
                    base_symbol: format!("{:#x}", ask.coin),
                    quote_symbol: format!("{:#x}", ask.quote),
                    reserve_usd: None,
                }));
            }
            let mut r = rows(&found, block);
            r.iter_mut().filter(|x| !hubs.contains(&x.token0) && !hubs.contains(&x.token1)).for_each(|x| x.source = SRC_PAIRS.into());
            if !r.is_empty() {
                n += r.len();
                store::save_pools(ctx, &r).await?;
                let _ = out.send(r).await;
            }
            store::set_last(ctx, f.id, SRC_PAIRS, k).await?;
        }
    }
    store::set_last(ctx, f.id, SRC_PAIRS, 0).await?;
    Ok(n)
}

/// Справочники видов рынка (п. 2 шапки) по монетам вселенной кусками dex_dex.universe_batch. Ошибки: dex.load_batch.
pub async fn dirs(ctx: &Ctx, batch: usize, coins: &[Address], hubs: &[Address], block: u64) -> GatewayResult<Vec<UniPool>> {
    let size = super::load_batch::batch(ctx)?;
    let mut found = Vec::new();
    for part in coins.chunks(batch.max(1)) {
        let names: HashMap<Address, String> = part.iter().map(|a| (*a, format!("{a:#x}"))).collect();
        found.extend(directories(ctx, &names, hubs, size).await);
    }
    Ok(rows(&found, block))
}
