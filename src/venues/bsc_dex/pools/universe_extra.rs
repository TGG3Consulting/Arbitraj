//! Файл: venues/bsc_dex/pools/universe_extra.rs
//! Что делает: решение 563 (этап 2г DEX ↔ DEX, 4.1.1 проекта) — хвост и наблюдатель вселенной для видов, у которых
//! событие создания есть, но рынок на него не подписан или разбирает его только со встречным токеном подписки:
//! - PancakeSwap StableSwap и Lista StableSwap — NewStableSwapPair фабрики: адрес пула — индексированное поле
//!   swapContract, монеты пула читаются тем же читателем, что у перечисления (universe_registry::with_tokens →
//!   stable_list.rs coins(k)): все пары пула. Подписи: Lista — lista-dao/moolah eb7d73a src/dex/StableSwapFactory.sol
//!   L32 `NewStableSwapPair(address indexed swapContract, address tokenA, address tokenB, address lp)` (эмит L176);
//!   PancakeSwap — PancakeStableSwapFactory.sol L38 (pancake-smart-contracts cb079908, abi_stable_u.rs)
//!   `NewStableSwapPair(address indexed swapContract, address tokenA, address tokenB, address tokenC, address LP)`;
//! - Ring (ring_few_v2) — PairCreated фабрики Ring (источник рынка, created_log.rs): пара обёрток → исходные монеты
//!   (universe_ring.rs, та же проверка Layout::wrapped, что у рынка).
//! - Fluid DEX T1 — LogDexDeployed фабрики (адрес пула — topic1), монеты — constantsView() (universe_fluid.rs).
//!
//! Состояние (все пулы фабрики до хвоста) даёт перечисление: StableSwap — pairLength/swapPairContract
//! (universe_registry.rs), Ring — allPairs (universe_waves.rs, волна 2), Fluid — totalDexes/getDexAddress (волна 3).
//! Кто вызывает: pools/universe_tail.rs (sources), pools/universe_special.rs (handles, resolve).
//! От чего зависит: ctx.rs, node/multicall.rs, pools/{families, universe_registry, universe_ring, universe_fluid,
//! universe_store, abi_v2v3}.rs.
//! Настройки: dex.factory [DEX]; dex.multicall3, dex_dex.universe_batch [bsc_dex].

use alloy::rpc::types::Log;
use alloy::sol_types::SolEvent;
use alloy_primitives::{Address, B256};

use super::super::ctx::Ctx;
use super::abi_v2v3::IV2Factory;
use super::families::{self, Family, Proto};
use super::family_variant::Variant;
use super::universe_store::{SRC_TAIL, UniPool};
use super::universe_tail::Source;

alloy::sol! {
    interface IPancakeStableEvents {
        event NewStableSwapPair(address indexed swapContract, address tokenA, address tokenB, address tokenC, address LP);
    }
    interface IListaStableEvents {
        event NewStableSwapPair(address indexed swapContract, address tokenA, address tokenB, address lp);
    }
}

/// topic0 события создания пула StableSwap вида. None — не StableSwap этого модуля. Ошибок нет.
pub fn stable_topic(p: Proto) -> Option<B256> {
    match p {
        Proto::PancakeStable => Some(IPancakeStableEvents::NewStableSwapPair::SIGNATURE_HASH),
        Proto::ListaStable => Some(IListaStableEvents::NewStableSwapPair::SIGNATURE_HASH),
        _ => None,
    }
}

/// Вид разбирается этим модулем (см. шапку). Ошибок нет.
pub fn handles(f: &Family) -> bool {
    stable_topic(f.proto).is_some() || f.variant == Variant::RingFew || super::universe_fluid::handles(f)
}

/// Источники хвоста вселенной этого модуля: NewStableSwapPair фабрик подключённых PancakeSwap/Lista StableSwap и
/// LogDexDeployed фабрик Fluid DEX T1 (Ring — источник рынка, created_log::sources). Ошибок нет (DEX без фабрики — пропуск).
pub fn sources(ctx: &Ctx) -> Vec<Source> {
    families::all(ctx)
        .into_iter()
        .filter(|f| families::classify(ctx, f.id).is_ok())
        .filter_map(|f| {
            let fluid = super::universe_fluid::handles(f).then(super::universe_fluid::topic);
            let topic = stable_topic(f.proto).or(fluid)?;
            let address = ctx.dex_addr("dex.factory", f.id).ok()?;
            Some(Source { address, topic, v4: false, family: f })
        })
        .collect()
}

/// Адрес пула из NewStableSwapPair (индексированное swapContract) — чистая функция. None — не событие вида. Ошибок нет.
pub fn stable_pool(f: &Family, log: &Log) -> Option<Address> {
    let topics = log.topics();
    (topics.first() == stable_topic(f.proto).as_ref() && topics.len() == 2).then(|| Address::from_word(topics[1]))
}

/// Строка пары обёрток Ring из PairCreated (до перевода на исходные монеты) — чистая функция. Ошибок нет.
pub fn ring_row(f: &Family, log: &Log) -> Option<UniPool> {
    let e = IV2Factory::PairCreated::decode_log_data(&log.inner.data).ok()?;
    Some(UniPool {
        family: f.id.to_string(),
        address: e.pair,
        token0: e.token0,
        token1: e.token1,
        source: SRC_TAIL.into(),
        block: log.block_number.unwrap_or_default(),
        live: true,
        id: None,
        multi: false,
        cand: None,
    })
}

/// Пулы события вида этого модуля (см. шапку). Принимает: окружение служб, вид, лог. Возвращает: пулы (не по ABI, нет
/// Multicall3/пачки или ответа узла — пусто: пул найдёт следующий проход перечисления). Ошибок нет.
pub async fn resolve(ctx: &Ctx, f: &'static Family, log: &Log) -> Vec<UniPool> {
    let (Some(mc), Ok(batch)) = (super::super::node::multicall::address(ctx), ctx.int("dex_dex.universe_batch")) else {
        return Vec::new();
    };
    let block = log.block_number.unwrap_or_default();
    if let Some(pool) = stable_pool(f, log) {
        let got = super::universe_registry::with_tokens(ctx, (mc, batch as usize), &[(f, pool)], SRC_TAIL, block).await;
        return got.unwrap_or_default();
    }
    if super::universe_fluid::handles(f) {
        let ok = log.topics().first() == Some(&super::universe_fluid::topic());
        let pools: Vec<Address> = log.topics().get(1).map(|t| Address::from_word(*t)).filter(|_| ok).into_iter().collect();
        let got = super::universe_fluid::rows(ctx, (mc, batch as usize), f, &pools, SRC_TAIL, block).await;
        return got.unwrap_or_default();
    }
    let Some(row) = ring_row(f, log).filter(|_| f.variant == Variant::RingFew) else {
        return Vec::new();
    };
    super::universe_ring::fix(ctx, (mc, batch as usize), f.id, vec![row]).await.unwrap_or_default()
}
