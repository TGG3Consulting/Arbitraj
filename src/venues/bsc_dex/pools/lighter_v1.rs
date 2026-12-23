//! Файл: venues/bsc_dex/pools/lighter_v1.rs
//! Что делает: решение 585 ч. 4 (группа 1) — чтение книги Lighter V1 одним блоком в PoolState::Levels. Исходники —
//! Sourcify 42161 exact_match: Factory 0x35642792abc96fa1e9ffe5f2f62a539bb80a8af4 (Factory.sol, OrderBook.sol),
//! Router 0x033c00fd922af40b6683fe5371380831a5b81d57 (Router.sol — factory.router() на цепи 19.12.2026).
//! • роли: фабрика — dex.factory (+ dex.factory_runtime_hash), роутер Lighter — dex.quoter (+ dex.quoter_runtime_hash):
//!   factory.router() = роутер; книга подтверждена фабрикой getOrderBookFromId(orderBookId()) = рынок, token0/token1
//!   книги = пара пула (token0 — база);
//! • заявки: Router.getLimitOrders(id) (у книги — только роутеру, OrderBook.sol L641-L680): asks и bids в порядке списка
//!   (лучшая первой). Вход базы (продажа) берёт bids: in_full = amount0, out_avail = amount1; вход котируемой (покупка)
//!   берёт asks: out_avail = amount0, in_full = amount1;
//! • правило — Rule::Lighter (sizeTick, priceMultiplier, id книги); комиссии в контракте нет.
//! Кто вызывает: pools/load.rs, pools/verify_stable_u.rs, pools/factory_ask.rs (getOrderBookFromTokenPair).
//! От чего зависит: book_read.rs, core/types/book_levels.rs.
//! Настройки: dex.factory, dex.factory_runtime_hash, dex.quoter, dex.quoter_runtime_hash [DEX].
use alloy_primitives::{Address, U256};
use serde_json::Value;

use crate::core::types::book_levels::{Level, LevelBook, Rule};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::book_read::{self as br, bad};
use super::families::Family;
use super::verify::{Candidate, Verdict};

const NAME: &str = "Lighter V1";

alloy::sol! {
    interface ILighter {
        function router() external view returns (address);
        function getOrderBookFromId(uint8 orderBookId) external view returns (address);
        function getOrderBookFromTokenPair(address token0, address token1) external view returns (address);
        function orderBookId() external view returns (uint8);
        function token0() external view returns (address);
        function token1() external view returns (address);
        function sizeTick() external view returns (uint128);
        function priceMultiplier() external view returns (uint128);
        function getLimitOrders(uint8 orderBookId) external view returns (uint32[] memory, address[] memory, uint256[] memory, uint256[] memory, bool[] memory);
        event LimitOrderCreated(uint32 indexed id, address indexed owner, uint256 amount0, uint256 amount1, bool isAsk);
        event LimitOrderCanceled(uint32 indexed id, address indexed owner, uint256 amount0, uint256 amount1, bool isAsk);
        event Swap(uint256 amount0, uint256 amount1, uint32 indexed askId, address askOwner, uint32 indexed bidId, address bidOwner);
        event OrderBookCreated(uint8 orderBookId, address orderBookAddress, address token0, address token1, uint8 logSizeTick, uint8 logPriceTick);
    }
}

/// Что делает: книга рынка `m` пары `pair` на блоке `at` (см. шапку). Возвращает: LevelBook. Ошибки: NotApplicable
/// (рынок или роли не подтверждены), NotConfigured, узел.
pub(super) async fn load(ctx: &Ctx, f: &Family, m: Address, pair: (Address, Address), at: &Value) -> GatewayResult<LevelBook> {
    let epoch = ctx.settings.generation();
    let factory = br::role(ctx, f, "dex.factory", "dex.factory_runtime_hash", at).await?;
    let router = br::role(ctx, f, "dex.quoter", "dex.quoter_runtime_hash", at).await?;
    let id = br::one(ctx, at, m, ILighter::orderBookIdCall {}).await?;
    let (t0, t1) = (br::one(ctx, at, m, ILighter::token0Call {}).await?, br::one(ctx, at, m, ILighter::token1Call {}).await?);
    if br::one(ctx, at, factory, ILighter::routerCall {}).await? != router
        || br::one(ctx, at, factory, ILighter::getOrderBookFromIdCall { orderBookId: id }).await? != m
        || super::discover::sorted(t0, t1) != pair
    {
        return Err(bad(ctx, NAME));
    }
    let tokens = [pair.0, pair.1];
    let base = usize::from(tokens[1] == t0);
    let st = U256::from(br::one(ctx, at, m, ILighter::sizeTickCall {}).await?);
    let pm = U256::from(br::one(ctx, at, m, ILighter::priceMultiplierCall {}).await?);
    let o = br::one(ctx, at, router, ILighter::getLimitOrdersCall { orderBookId: id }).await?;
    let (a0, a1, asks) = (o._2, o._3, o._4);
    if a0.len() != a1.len() || a0.len() != asks.len() || st.is_zero() || pm.is_zero() {
        return Err(bad(ctx, NAME));
    }
    let mut sides: [Vec<Level>; 2] = [Vec::new(), Vec::new()];
    for k in 0..a0.len() {
        let lvl = |out_avail, in_full| Level { out_avail, in_full, gas: 0, tick: 0, raw: 0, price: U256::ZERO };
        if a0[k].is_zero() || a1[k].is_zero() {
            continue;
        }
        if asks[k] {
            sides[1 - base].push(lvl(a0[k], a1[k]));
        } else {
            sides[base].push(lvl(a1[k], a0[k]));
        }
    }
    if epoch != ctx.settings.generation() {
        return Err(super::super::settings_epoch::moved(ctx));
    }
    Ok(LevelBook { market: m, tokens, sides, rule: Rule::Lighter { base, size_tick: st, price_mult: pm, book_id: id } })
}

/// Что делает: проверка кандидата (книга Lighter пары). Возвращает: итог. Ошибок нет.
pub(super) async fn verify(ctx: &Ctx, c: &Candidate) -> Verdict {
    br::verify(ctx, c, NAME, |m, pair, at| Box::pin(async move { load(ctx, c.family, m, pair, &at).await })).await
}

/// Темы событий книги (заявка создана, отменена, обмен) — перечитать книгу. Ошибок нет.
pub(super) fn topics() -> Vec<alloy_primitives::B256> {
    use alloy::sol_types::SolEvent;
    vec![ILighter::LimitOrderCreated::SIGNATURE_HASH, ILighter::LimitOrderCanceled::SIGNATURE_HASH, ILighter::Swap::SIGNATURE_HASH]
}

/// Тема создания книги фабрикой (хвост вселенной). Ошибок нет.
pub(super) fn created_topic() -> alloy_primitives::B256 {
    use alloy::sol_types::SolEvent;
    ILighter::OrderBookCreated::SIGNATURE_HASH
}

/// Книга и пара из лога OrderBookCreated. None — не этот лог. Ошибок нет.
pub(super) fn created(log: &alloy::rpc::types::Log) -> Option<(Address, Address, Address)> {
    use alloy::sol_types::SolEvent;
    ILighter::OrderBookCreated::decode_log(&log.inner).ok().map(|e| (e.orderBookAddress, e.token0, e.token1))
}

/// Вопрос рынка по паре: calldata getOrderBookFromTokenPair (порядок — как создано: база, котируемая). Ошибок нет.
pub(super) fn ask(base: Address, quote: Address) -> alloy_primitives::Bytes {
    use alloy::sol_types::SolCall;
    ILighter::getOrderBookFromTokenPairCall { token0: base, token1: quote }.abi_encode().into()
}

/// Разбор ответа getOrderBookFromTokenPair: адрес книги (ноль — нет). Ошибки: ответ не по ABI.
pub(super) fn answer(out: &[u8]) -> Result<Vec<Address>, String> {
    use alloy::sol_types::SolCall;
    let a = ILighter::getOrderBookFromTokenPairCall::abi_decode_returns_validate(out).map_err(|e| e.to_string())?;
    Ok(if a.is_zero() { Vec::new() } else { vec![a] })
}
