//! Файл: venues/bsc_dex/pools/universe_enum.rs
//! Что делает: решение 563 (этап 2 DEX ↔ DEX, 4.1.1 проекта, волны 0 и 2) — пулы V2-фабрик по СОСТОЯНИЮ своего узла
//! (работает и на обрезанном узле: это состояние, не логи), пачками Multicall3 через очередь служб с весом = числу
//! вызовов пачки (node/rpc.rs call_weighted, node/service_pace.rs):
//! - волна 0 (hub_pairs): getPair(x, y) фабрики для пар из ограниченного множества хабов H (якорь, обёртка натива,
//!   резервы Aave сети — aave_reserves) — основные круги в первые минуты, без перебора;
//! - волна 2 (step): кусок индексов allPairs(i) → getReserves() → у живых (оба резерва > 0) token0()/token1(); мёртвые
//!   дальше не читаются (Н2: дешёвый отсев). Порядок — от места чтения (universe_store uni_last), перезапуск продолжает.
//!
//! Разбор ответов — чистые функции (decode_*): их проверяет tests/dexdex_universe_enum.rs на записанных ответах.
//! Кто вызывает: pools/universe.rs (волны).
//! От чего зависит: ctx.rs, node/rpc.rs (call_weighted), node/multicall.rs (encode, decode), node/call.rs (view),
//! pools/abi_v2v3.rs (IV2Factory, IV2Pair), pools/universe_store.rs (UniPool).
//! Настройки: dex.multicall3 [bsc_dex] (без него служба не стартует — причина у вызывающего).
//!
//! Официальные интерфейсы: IUniswapV2Factory (allPairsLength, allPairs, getPair) —
//! https://github.com/Uniswap/v2-core/blob/master/contracts/interfaces/IUniswapV2Factory.sol ; IUniswapV2Pair (token0,
//! token1, getReserves) — https://github.com/Uniswap/v2-core/blob/master/contracts/interfaces/IUniswapV2Pair.sol ;
//! Aave V3 IPool.getReservesList — https://github.com/aave-dao/aave-v3-origin/blob/main/src/contracts/interfaces/IPool.sol ;
//! Multicall3.aggregate3 — https://github.com/mds1/multicall3/blob/main/src/Multicall3.sol .

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};
use serde_json::json;

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::super::node::{call, multicall, rpc};
use super::abi_v2v3::{IV2Factory, IV2Pair};
use super::universe_store::{SRC_ENUM, SRC_HUB, UniPool};

alloy::sol! {
    interface IUniV2Enum {
        function allPairsLength() external view returns (uint256);
        function allPairs(uint256 index) external view returns (address);
        function token0() external view returns (address);
        function token1() external view returns (address);
    }
    interface IAaveReserves {
        function getReservesList() external view returns (address[] memory);
    }
}

/// Ответ одного вызова пачки: байты или текст отката.
pub type Answer = Result<Bytes, String>;

/// Пачка служб: один eth_call aggregate3 на `latest` с весом = числу вызовов. Ошибки: узел, BadResponse.
pub async fn aggregate(ctx: &Ctx, mc: Address, calls: &[(Address, Bytes)]) -> GatewayResult<Vec<Answer>> {
    if calls.is_empty() {
        return Ok(Vec::new());
    }
    let input = multicall::encode(calls);
    let out: Bytes = rpc::call_weighted(ctx, calls.len(), "eth_call", json!([{ "to": mc, "input": input }, "latest"])).await?;
    multicall::decode(&out, calls.len()).map_err(|e| ctx.tag(e))
}

/// Пачки служб по `batch` вызовов (этап 2в: вызовов куска может быть больше пачки — монеты Curve, токены пулов).
/// Ошибки: узел, BadResponse.
pub async fn chunked(ctx: &Ctx, mc: Address, batch: usize, calls: &[(Address, Bytes)]) -> GatewayResult<Vec<Answer>> {
    let mut got = Vec::with_capacity(calls.len());
    for part in calls.chunks(batch.max(1)) {
        got.extend(aggregate(ctx, mc, part).await?);
    }
    Ok(got)
}

/// Число пар фабрики (allPairsLength). Ошибки: узел, ответ не по ABI.
pub async fn pairs_len(ctx: &Ctx, factory: Address) -> GatewayResult<u64> {
    let n: U256 = call::view(ctx, factory, &IUniV2Enum::allPairsLengthCall {}, "latest").await?;
    Ok(n.saturating_to())
}

/// Резервы Aave сети (getReservesList пула Aave V3) — хабы волны 0. Ошибки: узел, ответ не по ABI.
pub async fn aave_reserves(ctx: &Ctx, pool: Address) -> GatewayResult<Vec<Address>> {
    call::view(ctx, pool, &IAaveReserves::getReservesListCall {}, "latest").await
}

/// Адрес из ответа (ABI address); откат или не по ABI — None. Ошибок нет.
pub fn decode_addr(a: &Answer) -> Option<Address> {
    let b = a.as_ref().ok()?;
    IUniV2Enum::token0Call::abi_decode_returns(b).ok()
}

/// Жива ли пара: getReserves ответил и оба резерва > 0. Ошибок нет.
pub fn decode_alive(a: &Answer) -> bool {
    a.as_ref()
        .ok()
        .and_then(|b| IV2Pair::getReservesCall::abi_decode_returns(b).ok())
        .is_some_and(|r| !r.reserve0.is_zero() && !r.reserve1.is_zero())
}

/// Пары хабов `hubs` (каждая неупорядоченная пара — один getPair): найденные адреса (ненулевые) с токенами.
/// Ошибки: узел.
pub async fn hub_pairs(
    ctx: &Ctx,
    mc: Address,
    family: &str,
    factory: Address,
    hubs: &[Address],
    block: u64,
) -> GatewayResult<Vec<UniPool>> {
    let mut pairs = Vec::new();
    for (i, x) in hubs.iter().enumerate() {
        for y in &hubs[i + 1..] {
            pairs.push(if x < y { (*x, *y) } else { (*y, *x) });
        }
    }
    let calls: Vec<(Address, Bytes)> = pairs
        .iter()
        .map(|(a, b)| (factory, Bytes::from(IV2Factory::getPairCall { tokenA: *a, tokenB: *b }.abi_encode())))
        .collect();
    let got = aggregate(ctx, mc, &calls).await?;
    Ok(pairs
        .iter()
        .zip(&got)
        .filter_map(|((t0, t1), a)| {
            let addr = decode_addr(a).filter(|x| !x.is_zero())?;
            Some(UniPool {
                family: family.to_string(),
                address: addr,
                token0: *t0,
                token1: *t1,
                source: SRC_HUB.into(),
                block,
                live: true,
                id: None,
                multi: false,
                cand: None,
            })
        })
        .collect())
}

/// Итог куска перечисления: живые пары с токенами и число просмотренных индексов.
pub struct Step {
    pub live: Vec<UniPool>,
    pub seen: u64,
}

/// Кусок перечисления индексов from..from+n (см. шапку). Ошибки: узел (кусок перечитается).
pub async fn step(
    ctx: &Ctx,
    mc: Address,
    family: &str,
    factory: Address,
    from: u64,
    n: u64,
    block: u64,
) -> GatewayResult<Step> {
    let calls: Vec<(Address, Bytes)> = (from..from + n)
        .map(|i| (factory, Bytes::from(IUniV2Enum::allPairsCall { index: U256::from(i) }.abi_encode())))
        .collect();
    let pairs: Vec<Address> = aggregate(ctx, mc, &calls)
        .await?
        .iter()
        .filter_map(decode_addr)
        .filter(|a| !a.is_zero())
        .collect();
    let reserves: Vec<(Address, Bytes)> = pairs
        .iter()
        .map(|p| (*p, Bytes::from(IV2Pair::getReservesCall {}.abi_encode())))
        .collect();
    let alive: Vec<Address> = pairs
        .iter()
        .zip(aggregate(ctx, mc, &reserves).await?.iter())
        .filter(|(_, a)| decode_alive(a))
        .map(|(p, _)| *p)
        .collect();
    let mut tok = Vec::with_capacity(alive.len() * 2);
    for p in &alive {
        tok.push((*p, Bytes::from(IUniV2Enum::token0Call {}.abi_encode())));
        tok.push((*p, Bytes::from(IUniV2Enum::token1Call {}.abi_encode())));
    }
    let got = aggregate(ctx, mc, &tok).await?;
    let live = alive
        .iter()
        .zip(got.chunks(2))
        .filter_map(|(p, t)| {
            Some(UniPool {
                family: family.to_string(),
                address: *p,
                token0: decode_addr(&t[0])?,
                token1: decode_addr(t.get(1)?)?,
                source: SRC_ENUM.into(),
                block,
                live: true,
                id: None,
                multi: false,
                cand: None,
            })
        })
        .collect();
    Ok(Step { live, seen: n })
}
