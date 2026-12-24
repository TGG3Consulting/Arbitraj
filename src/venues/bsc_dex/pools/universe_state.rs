//! Файл: venues/bsc_dex/pools/universe_state.rs
//! Что делает: решение 563 (этап 2в DEX ↔ DEX, 4.1.2 проекта: «Синглтоны (V4, Infinity, Balancer V3 …) — чтением
//! состояния своим читателем вида») — количества токенов пула для предотбора по ликвидности у видов, чьи токены лежат
//! НЕ на адресе пула (balanceOf(пул) — ноль или общий баланс менеджера всех пулов):
//! - Uniswap V4 — StateView getSlot0 + getLiquidity (dex.state_view, как load_batch_cl.rs), PancakeSwap Infinity CL —
//!   те же геттеры у менеджера (ICLPoolManager): количества — виртуальные резервы текущей цены, L·2^96/√P и L·√P/2^96
//!   (в пределах тика пул CL — постоянное произведение на этих резервах, поэтому оценка сравнима с балансами пары V2);
//! - Infinity Bin — getSlot0 (активная корзина) + getBin(активная) менеджера: резервы активной корзины (оценка снизу);
//! - Balancer V2 — getPoolId() пула + getPoolTokens(poolId) хранилища (dex.vault): балансы пары;
//! - Balancer V3 — getPoolTokenInfo(пул) хранилища (dex.vault): balancesRaw пары.
//!
//! Пул с нативной валютой сети (адрес 0) не оценивается и не подключается (С11, решение 62); у обычного Uniswap V4
//! предотбор до этого ставит обёртку на место адреса 0 (решение 579, этап 3 — universe_v4n.rs), такие пулы идут дальше. Bancor 2.1
//! и Rubicon — universe_bancor.rs (резервы конвертера; мосты и Rubicon не берутся). Bancor V3, ключ пары справочника (UniPool.cand), прочие синглтоны (Ekubo) — геттера баланса пула
//! нет — подключаются без предотбора (Direct); их мелкие пулы спят в реестре, как у рынка (Entry.asleep).
//! Чтение — пачками Multicall3 очереди служб (universe_enum::aggregate), вес = числу вызовов.
//! Кто вызывает: pools/universe_screen.rs.
//! От чего зависит: ctx.rs, pools/{abi_v4, abi_balancer, abi_balancer_v3, families, universe_enum, universe_store}.rs.
//! Настройки: dex.state_view [uniswap_v4], dex.vault [Balancer V2/V3] — не задана: пул не оценивается (как у рынка).
//!
//! StateView — https://github.com/Uniswap/v4-periphery/blob/main/src/lens/StateView.sol ; ICLPoolManager / IBinPoolManager
//! — https://github.com/pancakeswap/infinity-core ; IVault.getPoolTokens —
//! https://github.com/balancer/balancer-v2-monorepo/blob/master/pkg/interfaces/contracts/vault/IVault.sol ;
//! IVaultExtension.getPoolTokenInfo — https://github.com/balancer/balancer-v3-monorepo .

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes, U256, U512};

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::abi_balancer::{IBalancerPool, IBalancerVault};
use super::abi_balancer_v3::IBalancerV3Vault;
use super::abi_v4::{IInfinityBin, IInfinityCl, IStateView};
use super::families::{self, Proto};
use super::universe_enum::{Answer, chunked};
use super::universe_store::UniPool;

/// Как оценивать пул.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// balanceOf(пул) обоих токенов (universe_screen.rs).
    Erc20,
    /// CL: геттеры у `to` (StateView или менеджер Infinity), PoolId.
    Cl { to: Address, id: B256 },
    /// Infinity Bin: менеджер, PoolId.
    Bin { manager: Address, id: B256 },
    BalancerV2 { vault: Address },
    BalancerV3 { vault: Address },
    /// Bancor 2.1: резервы конвертера (universe_bancor.rs).
    Bancor { wrapped: Address },
    /// Подключать без предотбора (геттера баланса пула нет).
    Direct,
    /// Не оценивается и не подключается (нативная валюта — С11; нет настройки читателя).
    Skip,
}

/// Вид оценки пула (см. шапку). Ошибок нет.
pub fn kind(ctx: &Ctx, p: &UniPool) -> Kind {
    if p.token0.is_zero() || p.token1.is_zero() {
        return Kind::Skip;
    }
    if p.cand.is_some() {
        return super::universe_bancor::keyed(ctx, p);
    }
    let Ok(f) = families::classify(ctx, &p.family) else {
        return Kind::Erc20;
    };
    let addr = |name: &str| ctx.dex_addr(name, f.id).ok();
    match (f.proto, p.id) {
        (Proto::UniswapV4, Some(id)) => addr("dex.state_view").map_or(Kind::Skip, |to| Kind::Cl { to, id }),
        (Proto::InfinityCl, Some(id)) => Kind::Cl { to: p.address, id },
        (Proto::InfinityBin, Some(id)) => Kind::Bin { manager: p.address, id },
        // Прочие синглтоны (Ekubo и др.) — геттера баланса пула нет: без предотбора.
        (_, Some(_)) => Kind::Direct,
        (Proto::BalancerV2, None) => addr("dex.vault").map_or(Kind::Skip, |vault| Kind::BalancerV2 { vault }),
        (Proto::BalancerV3, None) => addr("dex.vault").map_or(Kind::Skip, |vault| Kind::BalancerV3 { vault }),
        _ => super::universe_bancor::own(ctx, f),
    }
}

/// Виртуальные резервы CL (token0, token1) по √P (Q64.96) и L: L·2^96/√P и L·√P/2^96. √P = 0 — (0, 0). Ошибок нет.
pub fn cl_amounts(sqrt: U256, liquidity: u128) -> (U256, U256) {
    if sqrt.is_zero() {
        return (U256::ZERO, U256::ZERO);
    }
    let l = U512::from(liquidity);
    let s = U512::from(sqrt);
    let a0 = (l << 96) / s;
    let a1 = (l * s) >> 96;
    (U256::saturating_from(a0), U256::saturating_from(a1))
}

/// Виртуальные резервы CL по ответам getSlot0 и getLiquidity (StateView и менеджер Infinity CL — одна раскладка
/// ответа: uint160, int24, uint24, uint24 и uint128). Ошибок нет (откат, не по ABI — None).
pub fn cl_of(a: &[Answer]) -> Option<(U256, U256)> {
    let ok = |i: usize| a.get(i).and_then(|x| x.as_ref().ok());
    let s = ok(0).and_then(|b| IStateView::getSlot0Call::abi_decode_returns(b).ok())?;
    let l = ok(1).and_then(|b| IStateView::getLiquidityCall::abi_decode_returns(b).ok())?;
    Some(cl_amounts(U256::from(s.sqrtPriceX96), l))
}

/// Вызовы первой ступени пула. Ошибок нет.
fn first(k: Kind, p: &UniPool) -> Vec<(Address, Bytes)> {
    let b = |x: Vec<u8>| Bytes::from(x);
    match k {
        Kind::Cl { to, id } if to == p.address => vec![
            (to, b(IInfinityCl::getSlot0Call { id }.abi_encode())),
            (to, b(IInfinityCl::getLiquidityCall { id }.abi_encode())),
        ],
        Kind::Cl { to, id } => vec![
            (to, b(IStateView::getSlot0Call { poolId: id }.abi_encode())),
            (to, b(IStateView::getLiquidityCall { poolId: id }.abi_encode())),
        ],
        Kind::Bin { manager, id } => vec![(manager, b(IInfinityBin::getSlot0Call { id }.abi_encode()))],
        Kind::BalancerV2 { .. } => vec![(p.address, b(IBalancerPool::getPoolIdCall {}.abi_encode()))],
        Kind::BalancerV3 { vault } => vec![(vault, b(IBalancerV3Vault::getPoolTokenInfoCall { pool: p.address }.abi_encode()))],
        Kind::Bancor { wrapped } => super::universe_bancor::calls(p, wrapped),
        _ => Vec::new(),
    }
}

/// Итог первой ступени: количества или вызов второй ступени. Ошибок нет (не по ABI — None).
enum Step {
    Done(Option<(U256, U256)>),
    Next((Address, Bytes)),
}

/// Балансы пары из списков токенов и балансов пула. Ошибок нет.
fn pick(p: &UniPool, tokens: &[Address], bal: &[U256]) -> Option<(U256, U256)> {
    let at = |t: Address| tokens.iter().position(|x| *x == t).and_then(|i| bal.get(i).copied());
    at(p.token0).zip(at(p.token1))
}

/// Разбор первой ступени (чистая функция — проверяют тесты на записанных ответах). Ошибок нет.
fn after_first(k: Kind, p: &UniPool, a: &[Answer]) -> Step {
    let ok = |i: usize| a.get(i).and_then(|x| x.as_ref().ok());
    match k {
        Kind::Cl { .. } => Step::Done(cl_of(a)),
        Kind::Bin { manager, id } => match ok(0).and_then(|b| IInfinityBin::getSlot0Call::abi_decode_returns(b).ok()) {
            Some(s) => Step::Next((manager, Bytes::from(IInfinityBin::getBinCall { id, binId: s.activeId }.abi_encode()))),
            None => Step::Done(None),
        },
        Kind::BalancerV2 { vault } => match ok(0).and_then(|b| IBalancerPool::getPoolIdCall::abi_decode_returns(b).ok()) {
            Some(pid) => Step::Next((vault, Bytes::from(IBalancerVault::getPoolTokensCall { poolId: pid }.abi_encode()))),
            None => Step::Done(None),
        },
        Kind::BalancerV3 { .. } => Step::Done(
            ok(0)
                .and_then(|b| IBalancerV3Vault::getPoolTokenInfoCall::abi_decode_returns(b).ok())
                .and_then(|r| pick(p, &r.tokens, &r.balancesRaw)),
        ),
        Kind::Bancor { wrapped } => Step::Done(super::universe_bancor::amounts(p, wrapped, a)),
        _ => Step::Done(None),
    }
}

/// Разбор второй ступени. Ошибок нет (не по ABI — None).
fn after_second(k: Kind, p: &UniPool, a: &Answer) -> Option<(U256, U256)> {
    let b = a.as_ref().ok()?;
    match k {
        Kind::Bin { .. } => {
            let r = IInfinityBin::getBinCall::abi_decode_returns(b).ok()?;
            Some((U256::from(r.binReserveX), U256::from(r.binReserveY)))
        }
        Kind::BalancerV2 { .. } => {
            let r = IBalancerVault::getPoolTokensCall::abi_decode_returns(b).ok()?;
            pick(p, &r.tokens, &r.balances)
        }
        _ => None,
    }
}

/// Количества (token0, token1) в наименьших единицах для пулов `pools` (виды — kind, не Erc20/Direct/Skip): по пулу —
/// Some или None (не прочитан, не по ABI). Ошибки: узел (кусок повторится).
pub async fn read(ctx: &Ctx, mc: Address, batch: usize, pools: &[(UniPool, Kind)]) -> GatewayResult<Vec<Option<(U256, U256)>>> {
    let firsts: Vec<Vec<(Address, Bytes)>> = pools.iter().map(|(p, k)| first(*k, p)).collect();
    let flat: Vec<(Address, Bytes)> = firsts.iter().flatten().cloned().collect();
    let got = chunked(ctx, mc, batch, &flat).await?;
    let mut at = 0;
    let mut out: Vec<Option<(U256, U256)>> = Vec::with_capacity(pools.len());
    let mut next: Vec<(usize, (Address, Bytes))> = Vec::new();
    for ((p, k), calls) in pools.iter().zip(&firsts) {
        let part = &got[at..at + calls.len()];
        at += calls.len();
        match after_first(*k, p, part) {
            Step::Done(x) => out.push(x),
            Step::Next(c) => {
                next.push((out.len(), c));
                out.push(None);
            }
        }
    }
    let calls: Vec<(Address, Bytes)> = next.iter().map(|x| x.1.clone()).collect();
    let got = chunked(ctx, mc, batch, &calls).await?;
    for ((i, _), a) in next.iter().zip(&got) {
        out[*i] = after_second(pools[*i].1, &pools[*i].0, a);
    }
    Ok(out)
}
