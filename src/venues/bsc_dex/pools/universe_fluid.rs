//! Файл: venues/bsc_dex/pools/universe_fluid.rs
//! Что делает: решение 563 (этап 2г DEX ↔ DEX, 4.1.1 проекта) — пулы Fluid DEX T1 (fluid_t1) во вселенной. Рынок берёт
//! их только из справочника индексатора (created_log.rs: LogDexDeployed токенов не несёт). Источник вселенной — состояние
//! фабрики и её событие (Instadapp/fluid-contracts-public main, contracts/protocols/dex/factory/main.sol):
//! - перечисление: totalDexes() (L265-L267) и getDexAddress(dexId) (L246-L248) для dexId = 1..totalDexes — номера
//!   выдаются с единицы (`dexId_ = ++_totalDexes`, L228); адрес — детерминированный (AddressCalcs);
//! - хвост: LogDexDeployed(address indexed dex, uint256 indexed dexId) (L62, эмит L240) — адрес пула из topic1.
//!
//! Монеты пула — constantsView() пула (token0/token1, abi_fluid.rs — тот же вызов, что у проверки verify_fluid.rs);
//! метка нативной монеты 0xEeee… → dex.native_wrapped (как verify_fluid.rs coin). Запасы пула лежат в слое ликвидности,
//! не на адресе пула — без предотбора (UniPool.cand = адрес пула → universe_state.rs Direct).
//! Кто вызывает: pools/universe_more.rs (перечисление), pools/universe_extra.rs (хвост).
//! От чего зависит: ctx.rs, pools/{abi_fluid, families, universe_enum, universe_store}.rs.
//! Настройки: dex.factory [DEX fluid_t1]; dex.native_wrapped, dex.multicall3, dex_dex.universe_batch [bsc_dex].

use alloy::sol_types::{SolCall, SolEvent};
use alloy_primitives::{Address, B256, Bytes, U256};

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::abi_fluid::{IFluidDexT1, NATIVE};
use super::families::{Family, Proto};
use super::universe_enum::{Answer, chunked};
use super::universe_store::UniPool;

alloy::sol! {
    interface IUniFluidFactory {
        function totalDexes() external view returns (uint256);
        function getDexAddress(uint256 dexId_) external view returns (address dex_);
        event LogDexDeployed(address indexed dex, uint256 indexed dexId);
    }
}

/// topic0 LogDexDeployed. Ошибок нет.
pub fn topic() -> B256 {
    IUniFluidFactory::LogDexDeployed::SIGNATURE_HASH
}

/// Вид — Fluid DEX T1. Ошибок нет.
pub fn handles(f: &Family) -> bool {
    f.proto == Proto::FluidT1
}

/// Строка пула по ответу constantsView() (чистая функция): метка натива → `wrapped`; не по ABI, нулевая или одинаковая
/// монета — None. Ошибок нет.
pub fn row(family: &str, pool: Address, answer: &Answer, wrapped: Address, source: &str, block: u64) -> Option<UniPool> {
    let cv = IFluidDexT1::constantsViewCall::abi_decode_returns(answer.as_ref().ok()?).ok()?;
    let coin = |t: Address| if t == NATIVE { wrapped } else { t };
    let (a, b) = (coin(cv.token0), coin(cv.token1));
    if a.is_zero() || b.is_zero() || a == b {
        return None;
    }
    let (t0, t1) = super::discover::sorted(a, b);
    Some(UniPool {
        family: family.to_string(),
        address: pool,
        token0: t0,
        token1: t1,
        source: source.to_string(),
        block,
        live: true,
        id: None,
        multi: false,
        cand: Some(format!("{pool:#x}")),
    })
}

/// Строки пулов `pools` (constantsView пачками очереди служб). Ошибки: узел, dex.native_wrapped.
pub async fn rows(ctx: &Ctx, (mc, batch): (Address, usize), f: &Family, pools: &[Address], source: &str, block: u64) -> GatewayResult<Vec<UniPool>> {
    let wrapped = ctx.addr("dex.native_wrapped")?;
    let call = Bytes::from(IFluidDexT1::constantsViewCall {}.abi_encode());
    let calls: Vec<(Address, Bytes)> = pools.iter().map(|p| (*p, call.clone())).collect();
    let got = chunked(ctx, mc, batch, &calls).await?;
    Ok(pools.iter().zip(&got).filter_map(|(p, a)| row(f.id, *p, a, wrapped, source, block)).collect())
}

/// Все пулы фабрики вида `f` (перечисление, см. шапку). Ошибки: dex.factory, узел (ответ не по ABI — пусто).
pub async fn find(ctx: &Ctx, cfg: (Address, usize), f: &Family, block: u64) -> GatewayResult<Vec<UniPool>> {
    let factory = ctx.dex_addr("dex.factory", f.id)?;
    let n = chunked(ctx, cfg.0, cfg.1, &[(factory, Bytes::from(IUniFluidFactory::totalDexesCall {}.abi_encode()))]).await?;
    let Some(total) = n.first().and_then(|a| IUniFluidFactory::totalDexesCall::abi_decode_returns(a.as_ref().ok()?).ok()) else {
        return Ok(Vec::new());
    };
    let total: u64 = total.saturating_to();
    let calls: Vec<(Address, Bytes)> = (1..=total)
        .map(|i| (factory, Bytes::from(IUniFluidFactory::getDexAddressCall { dexId_: U256::from(i) }.abi_encode())))
        .collect();
    let got = chunked(ctx, cfg.0, cfg.1, &calls).await?;
    let pools: Vec<Address> = got
        .iter()
        .filter_map(|a| IUniFluidFactory::getDexAddressCall::abi_decode_returns(a.as_ref().ok()?).ok())
        .filter(|a| !a.is_zero())
        .collect();
    rows(ctx, cfg, f, &pools, super::universe_store::SRC_ENUM, block).await
}
