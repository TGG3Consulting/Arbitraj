//! Файл: venues/bsc_dex/pools/universe_balancer.rs
//! Что делает: решение 563 (этап 2б DEX ↔ DEX, 4.1.1 проекта — хвост Balancer V2) — пулы Balancer V2 для хвоста и
//! наблюдателя новых пулов вселенной (universe_tail.rs, universe_watch.rs): у Balancer V2 пул регистрирует хранилище,
//! токены — в событии TokensRegistered(poolId, tokens, assetManagers) от адреса Vault (dex.vault); адрес пула — первые
//! 20 байт poolId (Vault.sol: poolId = адрес пула | специализация | номер). Свой токен пула (BPT в ComposableStable) из
//! пар исключается. Этап 2в: все пары пула (universe_pairs.rs — у многотокенного запись на пару, ссылка Multi при
//! dex.multi_pair = да). Проверка пары на узле — verify_balancer.rs (как у рынка, universe_attach.rs); ликвидность —
//! getPoolTokens хранилища (universe_state.rs).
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

/// Пулы из TokensRegistered (см. шапку): все пары токенов пула (universe_pairs.rs). Не по ABI — пусто. Ошибок нет.
pub fn parse(f: &Family, log: &Log) -> Vec<UniPool> {
    let Ok(e) = IBalancerV2Registry::TokensRegistered::decode_log_data(&log.inner.data) else {
        return Vec::new();
    };
    let pool = Address::from_slice(&e.poolId[..20]);
    super::universe_pairs::of(f.id, pool, &e.tokens, SRC_TAIL, log.block_number.unwrap_or_default())
}
