//! Файл: venues/bsc_dex/pools/universe_registry.rs
//! Что делает: решение 563 (этап 2в DEX ↔ DEX, 4.1.1 проекта: «Фабрики, у которых перечисление ответило вызовом на
//! своём узле» — node-facts-2 п. 1) — пулы фабрик НЕ вида V2 по СОСТОЯНИЮ своего узла (работает на обрезанном узле —
//! это не логи; на BSC/Base так находятся пулы старше окна логов). Функция перечисления берётся та, что ОТВЕТИЛА на
//! узле (probe — счётчики пачкой Multicall3, первый ответивший по порядку FORMS), не догадка по имени:
//! allPairsLength/allPairs(i) (Solidly V1, Nomiswap, Smardex, Camelot V2 и др.), allPoolsLength/allPools(i) (Kyber
//! Classic, Aerodrome, Slipstream, Topaz), pool_count/pool_list(i) (фабрики Curve: stableswap-ng, twocrypto-ng,
//! tricrypto-ng, plain, crypto v1), getNumberOfLBPairs/getLBPairAtIndex(i) (Liquidity Book), poolCount/lookup(от, до)
//! (Maverick V2), poolsLength/poolsSlice(от, до) (EulerSwap), этап 2г — pairLength/swapPairContract(i) (PancakeSwap
//! и Lista StableSwap: lista-dao/moolah eb7d73a src/dex/StableSwapFactory.sol L20-L21, L173-L174; PancakeSwap —
//! pancakeswap/infinity-universal-router src/interfaces/IStableSwapFactory.sol pairLength). Ни одна не ответила — фабрика без перечисления (хвост,
//! импорт). Токены пула — по виду (tokens): Curve и пулы списка — stable_list.rs (coins(k) до отката, getTokens …),
//! LB — getTokenX/getTokenY (v2.0 — tokenX/tokenY), Maverick V2 — tokenA/tokenB, EulerSwap — getAssets, прочие —
//! token0/token1. Пары — universe_pairs.rs (многотокенный Curve — запись на пару). Кусок — dex_dex.universe_batch
//! индексов от места чтения (uni_last (id DEX, «enum»)), перезапуск продолжает.
//! Кто вызывает: pools/universe_waves.rs.
//! От чего зависит: ctx.rs, pools/{universe_enum (aggregate), universe_pairs, universe_store, stable_list, families}.rs.
//! Настройки: dex.factory [DEX]; dex.multicall3, dex_dex.universe_batch [bsc_dex].
//!
//! Интерфейсы: IUniswapV2Factory; Aerodrome PoolFactory.allPools — https://github.com/aerodrome-finance/contracts ;
//! Curve Factory pool_count/pool_list — https://docs.curve.finance/factory/stableswap-ng/overview/ ; LBFactory
//! getNumberOfLBPairs/getLBPairAtIndex — https://github.com/traderjoe-xyz/joe-v2/blob/main/src/interfaces/ILBFactory.sol ;
//! IMaverickV2Factory.lookup — https://github.com/maverickprotocol/v2-common ; EulerSwapFactory.poolsSlice —
//! https://github.com/euler-xyz/euler-swap .

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};

use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::families::{Family, Proto};
use super::universe_enum::{Answer, aggregate, chunked};
use super::universe_store::{SRC_ENUM, UniPool};

alloy::sol! {
    interface IUniRegistry {
        function allPairsLength() external view returns (uint256);
        function allPairs(uint256 i) external view returns (address);
        function allPoolsLength() external view returns (uint256);
        function allPools(uint256 i) external view returns (address);
        function pool_count() external view returns (uint256);
        function pool_list(uint256 i) external view returns (address);
        function getNumberOfLBPairs() external view returns (uint256);
        function getLBPairAtIndex(uint256 i) external view returns (address);
        function poolCount() external view returns (uint256);
        function lookup(uint256 startIndex, uint256 endIndex) external view returns (address[] memory);
        function poolsLength() external view returns (uint256);
        function poolsSlice(uint256 start, uint256 end) external view returns (address[] memory);
        function pairLength() external view returns (uint256);
        function swapPairContract(uint256 i) external view returns (address);
    }
    interface IUniPoolTokens {
        function token0() external view returns (address);
        function token1() external view returns (address);
        function getTokenX() external view returns (address);
        function getTokenY() external view returns (address);
        function tokenX() external view returns (address);
        function tokenY() external view returns (address);
        function tokenA() external view returns (address);
        function tokenB() external view returns (address);
        function getAssets() external view returns (address a, address b);
    }
}

/// Форма перечисления (порядок проверки на узле).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    AllPairs,
    AllPools,
    PoolList,
    LbPairs,
    Lookup,
    Slice,
    SwapPairs,
}

/// Порядок проверки счётчиков.
pub const FORMS: [Form; 7] = [Form::AllPairs, Form::AllPools, Form::PoolList, Form::LbPairs, Form::Lookup, Form::Slice, Form::SwapPairs];

/// Вызов счётчика формы. Ошибок нет.
pub fn count_call(f: Form) -> Bytes {
    Bytes::from(match f {
        Form::AllPairs => IUniRegistry::allPairsLengthCall {}.abi_encode(),
        Form::AllPools => IUniRegistry::allPoolsLengthCall {}.abi_encode(),
        Form::PoolList => IUniRegistry::pool_countCall {}.abi_encode(),
        Form::LbPairs => IUniRegistry::getNumberOfLBPairsCall {}.abi_encode(),
        Form::Lookup => IUniRegistry::poolCountCall {}.abi_encode(),
        Form::Slice => IUniRegistry::poolsLengthCall {}.abi_encode(),
        Form::SwapPairs => IUniRegistry::pairLengthCall {}.abi_encode(),
    })
}

/// Первая ответившая форма и число пулов (чистая функция по ответам счётчиков в порядке FORMS). None — ни одна.
/// Ошибок нет.
pub fn pick(answers: &[Answer]) -> Option<(Form, u64)> {
    FORMS.iter().zip(answers).find_map(|(f, a)| {
        let b = a.as_ref().ok()?;
        let n = IUniRegistry::allPairsLengthCall::abi_decode_returns(b).ok()?;
        Some((*f, n.saturating_to()))
    })
}

/// Проверка фабрики на узле: форма перечисления и число пулов. Ошибки: узел.
pub async fn probe(ctx: &Ctx, mc: Address, factory: Address) -> GatewayResult<Option<(Form, u64)>> {
    let calls: Vec<(Address, Bytes)> = FORMS.iter().map(|f| (factory, count_call(*f))).collect();
    Ok(pick(&aggregate(ctx, mc, &calls).await?))
}

/// Вызовы куска [from, from+n): по индексу — по вызову на пул; срез — один вызов. Ошибок нет.
pub fn item_calls(form: Form, factory: Address, from: u64, n: u64) -> Vec<(Address, Bytes)> {
    let i = |k: u64| U256::from(k);
    let one = |d: Vec<u8>| (factory, Bytes::from(d));
    match form {
        Form::Lookup => vec![one(IUniRegistry::lookupCall { startIndex: i(from), endIndex: i(from + n) }.abi_encode())],
        Form::Slice => vec![one(IUniRegistry::poolsSliceCall { start: i(from), end: i(from + n) }.abi_encode())],
        _ => (from..from + n)
            .map(|k| {
                one(match form {
                    Form::AllPairs => IUniRegistry::allPairsCall { i: i(k) }.abi_encode(),
                    Form::AllPools => IUniRegistry::allPoolsCall { i: i(k) }.abi_encode(),
                    Form::PoolList => IUniRegistry::pool_listCall { i: i(k) }.abi_encode(),
                    Form::SwapPairs => IUniRegistry::swapPairContractCall { i: i(k) }.abi_encode(),
                    _ => IUniRegistry::getLBPairAtIndexCall { i: i(k) }.abi_encode(),
                })
            })
            .collect(),
    }
}

/// Адреса пулов из ответов куска (чистая функция). Ошибок нет (откат, не по ABI — пропуск).
pub fn items(form: Form, answers: &[Answer]) -> Vec<Address> {
    let ok = answers.iter().filter_map(|a| a.as_ref().ok());
    match form {
        Form::Lookup | Form::Slice => ok.flat_map(|b| IUniRegistry::lookupCall::abi_decode_returns(b).unwrap_or_default()).collect(),
        _ => ok.filter_map(|b| IUniRegistry::allPairsCall::abi_decode_returns(b).ok()).filter(|a| !a.is_zero()).collect(),
    }
}

/// Монеты пула читаются как у пулов списка (stable_list.rs): Curve (в т.ч. crypto), PancakeSwap/Lista StableSwap и
/// виды списка dex.stable_pools. Ошибок нет.
fn coins_kind(p: Proto) -> bool {
    matches!(p, Proto::CurveStable | Proto::CurveNg | Proto::PancakeStable | Proto::ListaStable)
        || p.is_curve_crypto()
        || super::stable_list::is_listed_kind(p)
}

/// Вызовы «токены пула» по виду (см. шапку). Ошибок нет.
pub fn token_calls(f: &Family, pool: Address) -> Vec<(Address, Bytes)> {
    let c = |d: Vec<u8>| (pool, Bytes::from(d));
    match f.proto {
        p if coins_kind(p) => super::stable_list::token_calls(p, pool),
        Proto::LbV21 | Proto::LbV22 => vec![c(IUniPoolTokens::getTokenXCall {}.abi_encode()), c(IUniPoolTokens::getTokenYCall {}.abi_encode())],
        Proto::LbV20 => vec![c(IUniPoolTokens::tokenXCall {}.abi_encode()), c(IUniPoolTokens::tokenYCall {}.abi_encode())],
        Proto::Maverick => vec![c(IUniPoolTokens::tokenACall {}.abi_encode()), c(IUniPoolTokens::tokenBCall {}.abi_encode())],
        _ if f.variant.euler() => vec![c(IUniPoolTokens::getAssetsCall {}.abi_encode())],
        _ => vec![c(IUniPoolTokens::token0Call {}.abi_encode()), c(IUniPoolTokens::token1Call {}.abi_encode())],
    }
}

/// Токены пула по ответам token_calls (чистая функция). Ошибок нет (не прочитаны — пусто).
pub fn tokens(f: &Family, a: &[Answer]) -> Vec<Address> {
    let p = f.proto;
    if coins_kind(p) {
        return super::stable_list::tokens(p, a).unwrap_or_default();
    }
    if f.variant.euler() {
        let r = a.first().and_then(|x| x.as_ref().ok()).and_then(|b| IUniPoolTokens::getAssetsCall::abi_decode_returns(b).ok());
        return r.map(|r| vec![r.a, r.b]).unwrap_or_default();
    }
    let one = |x: &Answer| x.as_ref().ok().and_then(|b| IUniPoolTokens::token0Call::abi_decode_returns(b).ok());
    a.iter().map(one).collect::<Option<Vec<Address>>>().unwrap_or_default()
}

/// Кусок перечисления фабрики: пулы индексов [from, from+n) с токенами (with_tokens). Ошибки: узел (кусок перечитается).
pub async fn step(ctx: &Ctx, (mc, batch): (Address, usize), f: &Family, factory: Address, form: Form, (from, n): (u64, u64), block: u64) -> GatewayResult<Vec<UniPool>> {
    let pools = items(form, &chunked(ctx, mc, batch, &item_calls(form, factory, from, n)).await?);
    let list: Vec<(&Family, Address)> = pools.into_iter().map(|p| (f, p)).collect();
    with_tokens(ctx, (mc, batch), &list, SRC_ENUM, block).await
}

/// Пулы `list` (вид, адрес) с токенами по виду: все пары пула (universe_pairs.rs); токены не прочитаны — пул пропущен.
/// Этап 2в: и пулы списков dex.stable_pools (stable_list::listed — виды без событий и фабрик, 4.1.1). Ошибки: узел.
pub async fn with_tokens(ctx: &Ctx, (mc, batch): (Address, usize), list: &[(&Family, Address)], src: &str, block: u64) -> GatewayResult<Vec<UniPool>> {
    let per: Vec<Vec<(Address, Bytes)>> = list.iter().map(|(f, p)| token_calls(f, *p)).collect();
    let flat: Vec<(Address, Bytes)> = per.iter().flatten().cloned().collect();
    let got = chunked(ctx, mc, batch, &flat).await?;
    let mut out = Vec::new();
    let mut at = 0;
    for ((f, pool), calls) in list.iter().zip(&per) {
        let t = tokens(f, &got[at..at + calls.len()]);
        // Этап 2г: метка натива 0xEeee… PancakeSwap/Lista StableSwap — обёртка, как у рынка (stable_native.rs).
        let t = if matches!(f.proto, Proto::PancakeStable | Proto::ListaStable) { super::stable_native::pair_coins(&t, super::stable_native::wrapped(ctx)).unwrap_or_default() } else { t };
        at += calls.len();
        out.extend(super::universe_pairs::of(f.id, *pool, &t, src, block));
    }
    Ok(out)
}
