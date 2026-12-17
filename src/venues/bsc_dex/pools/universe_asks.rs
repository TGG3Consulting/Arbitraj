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
//! Пары — «монета вселенной × хаб» (монеты — токены вселенной Universe.tokens, хабы — волны 0): у вопроса по паре
//! перечисления нет, все пары «монета × монета» — квадрат числа монет; пары между двумя не-хабами эти виды не дают.
//! Строки — в порядке рынка «монета, встречный» (проверки рынка различают стороны); пул с несколькими парами или ключ не
//! адрес — UniPool.cand (без предотбора), иначе — предотбор по balanceOf пула (universe_screen.rs).
//! Кто вызывает: pools/universe_more.rs.
//! От чего зависит: ctx.rs, directory/gt_parse.rs (IndexedPool), pools/{factory_calls, factory_ask, woo_quote,
//! stable_list (Extra), families, universe_enum, universe_store} и справочники видов (см. п. 2).
//! Настройки: через вызываемые — как у поиска по фабрикам рынка (dex.factory, dex.v3_fee_tiers, dex.load_batch и др.).

use std::collections::{HashMap, HashSet};

use alloy_primitives::Address;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::directory::gt_parse::IndexedPool;
use super::factory_ask::decode_q;
use super::families::{Family, Proto};
use super::family_variant::Variant;
use super::stable_list::Extra;
use super::universe_enum::chunked;
use super::universe_store::{SRC_ENUM, UniPool};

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
/// неответы справочников — у рынка; здесь — только найденное).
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

/// Проход (см. шапку). Принимает: окружение служб, (Multicall3, пачка), монеты вселенной, хабы, V2-виды без
/// перечисления, блок. Возвращает: строки вселенной. Ошибки: узел (вопросы по паре); настройки — как у рынка (dex.load_batch).
pub async fn find(ctx: &Ctx, (mc, batch): (Address, usize), coins: &[Address], hubs: &[Address], no_enum: &[String], block: u64) -> GatewayResult<Vec<UniPool>> {
    let size = super::load_batch::batch(ctx)?;
    let (woo, _, _) = super::woo_quote::read(ctx, size).await;
    let plan = super::factory_calls::plan(ctx, coins, hubs, &woo)?;
    let picked: Vec<usize> = (0..plan.asks.len()).filter(|i| gap(plan.asks[*i].family, no_enum)).collect();
    let calls: Vec<_> = picked.iter().map(|i| plan.calls[*i].clone()).collect();
    let got = chunked(ctx, mc, batch, &calls).await?;
    let mut found = Vec::new();
    for (i, a) in picked.iter().zip(&got) {
        let ask = &plan.asks[*i];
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
    let names: HashMap<Address, String> = coins.iter().map(|a| (*a, format!("{a:#x}"))).collect();
    found.extend(directories(ctx, &names, hubs, size).await);
    Ok(rows(&found, block))
}
