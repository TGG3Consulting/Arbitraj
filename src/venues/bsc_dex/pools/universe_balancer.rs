//! Файл: venues/bsc_dex/pools/universe_balancer.rs
//! Что делает: решение 563 (этап 2б DEX ↔ DEX, 4.1.1 проекта — хвост Balancer V2) — пулы Balancer V2 для хвоста и
//! наблюдателя новых пулов вселенной (universe_tail.rs, universe_watch.rs): у Balancer V2 пул регистрирует хранилище,
//! токены — в событии TokensRegistered(poolId, tokens, assetManagers) от адреса Vault (dex.vault); адрес пула — первые
//! 20 байт poolId (Vault.sol: poolId = адрес пула | специализация | номер). Свой токен пула (BPT в ComposableStable) из
//! пары исключается. Берутся пулы из ДВУХ токенов (одна пара — одна запись вселенной); многотокенные — пропуск (их пары
//! вселенная пока не хранит: одна запись на адрес — docs/TASKS.md). Проверка пары на узле — verify_balancer.rs (как у
//! рынка, universe_attach.rs).
//! Кто вызывает: pools/universe_tail.rs (sources, parse).
//! От чего зависит: ctx.rs, pools/families.rs, pools/universe_store.rs, pools/universe_tail.rs (Source).
//! Настройки: dex.vault [DEX Balancer V2].
//!
//! TokensRegistered — https://github.com/balancer/balancer-v2-monorepo/blob/master/pkg/interfaces/contracts/vault/IVault.sol ;
//! poolId — https://github.com/balancer/balancer-v2-monorepo/blob/master/pkg/vault/contracts/PoolRegistry.sol .

use alloy::rpc::types::Log;
use alloy::sol_types::SolEvent;
use alloy_primitives::Address;

use super::super::ctx::Ctx;
use super::families::{self, Family, Proto};
use super::universe_store::{SRC_TAIL, UniPool};
use super::universe_tail::Source;

alloy::sol! {
    interface IBalancerV2Registry {
        event TokensRegistered(bytes32 indexed poolId, address[] tokens, address[] assetManagers);
    }
}

/// Источники хвоста: хранилища подключённых DEX вида Balancer V2. Ошибок нет.
pub fn sources(ctx: &Ctx) -> Vec<Source> {
    families::all(ctx)
        .into_iter()
        .filter(|f| f.proto == Proto::BalancerV2 && families::classify(ctx, f.id).is_ok())
        .filter_map(|f| {
            let address = ctx.dex_addr("dex.vault", f.id).ok()?;
            Some(Source { address, topic: IBalancerV2Registry::TokensRegistered::SIGNATURE_HASH, v4: false, family: f })
        })
        .collect()
}

/// Пул двух токенов из TokensRegistered (см. шапку). None — не по ABI или не два токена. Ошибок нет.
pub fn parse(f: &Family, log: &Log) -> Option<UniPool> {
    let e = IBalancerV2Registry::TokensRegistered::decode_log_data(&log.inner.data).ok()?;
    let pool = Address::from_slice(&e.poolId[..20]);
    let tokens: Vec<Address> = e.tokens.into_iter().filter(|t| *t != pool).collect();
    let [a, b] = tokens.as_slice() else {
        return None;
    };
    let (t0, t1) = super::discover::sorted(*a, *b);
    Some(UniPool {
        family: f.id.to_string(),
        address: pool,
        token0: t0,
        token1: t1,
        source: SRC_TAIL.into(),
        block: log.block_number.unwrap_or_default(),
        live: true,
        id: None,
    })
}
