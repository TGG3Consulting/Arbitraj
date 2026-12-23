//! Файл: venues/bsc_dex/pools/books/lighter_v1.rs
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
//!
//! Кто вызывает: pools/books/{load, events, quote, universe}.rs.
//! От чего зависит: read.rs, core/types/book_levels.rs.
//! Настройки: dex.factory, dex.factory_runtime_hash, dex.quoter, dex.quoter_runtime_hash [DEX].
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256};
use serde_json::Value;

use crate::core::types::book_levels::{Level, LevelBook, Rule};
use crate::gateway::errors::GatewayResult;

use super::super::super::ctx::Ctx;
use super::read::{self as br, bad};
use super::super::families::Family;
use super::super::nami_batch as batch;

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

/// Постоянное книги (фон, один раз на настройки — pools/books/load.rs rule): код фабрики и роутера, книга у фабрики,
/// роутер фабрики (setRouter — один раз), пара, sizeTick, priceMultiplier (immutable). Ошибки: NotApplicable, узел.
pub(super) async fn fixed(ctx: &Ctx, f: &Family, m: Address, pair: (Address, Address), at: &Value) -> GatewayResult<Rule> {
    let (factory, router) = (ctx.dex_addr("dex.factory", f.id)?, ctx.dex_addr("dex.quoter", f.id)?);
    let (id, a, b) = (ILighter::orderBookIdCall {}, ILighter::token0Call {}, ILighter::token1Call {});
    let (size, mult, own) = (ILighter::sizeTickCall {}, ILighter::priceMultiplierCall {}, ILighter::routerCall {});
    let calls = [
        batch::view(at, m, id.clone()),
        batch::view(at, m, a.clone()),
        batch::view(at, m, b.clone()),
        batch::view(at, m, size.clone()),
        batch::view(at, m, mult.clone()),
        batch::view(at, factory, own.clone()),
    ];
    let (_, _, [i, x, y, s, p, r]) = tokio::try_join!(
        br::role(ctx, f, "dex.factory", "dex.factory_runtime_hash", at),
        br::role(ctx, f, "dex.quoter", "dex.quoter_runtime_hash", at),
        batch::read(ctx, calls)
    )?;
    let (book_id, t0, t1) = (batch::decode(&i, id)?, batch::decode(&x, a)?, batch::decode(&y, b)?);
    let listed = br::one(ctx, at, factory, ILighter::getOrderBookFromIdCall { orderBookId: book_id }).await?;
    let (size_tick, price_mult) = (U256::from(batch::decode(&s, size)?), U256::from(batch::decode(&p, mult)?));
    let known = listed == m && batch::decode(&r, own)? == router && super::super::discover::sorted(t0, t1) == pair;
    if !known || size_tick.is_zero() || price_mult.is_zero() {
        return Err(bad(ctx, NAME));
    }
    Ok(Rule::Lighter { base: usize::from(pair.1 == t0), size_tick, price_mult, book_id })
}

/// Вызов заявок книги `id` у роутера Lighter. Ошибок нет.
pub(super) fn ask(id: u8) -> Vec<u8> {
    ILighter::getLimitOrdersCall { orderBookId: id }.abi_encode()
}

/// Стороны книги из ответа ask. Вход базы `base` (продажа) берёт bids (in_full = amount0, out_avail = amount1), вход
/// котируемой — asks (наоборот). None — ответ не по ABI или массивы разной длины. Ошибок нет.
pub(super) fn sides(raw: &[u8], base: usize) -> Option<[Vec<Level>; 2]> {
    let o = ILighter::getLimitOrdersCall::abi_decode_returns(raw).ok()?;
    let (a0, a1, asks) = (o._2, o._3, o._4);
    if a0.len() != a1.len() || a0.len() != asks.len() {
        return None;
    }
    let mut sides: [Vec<Level>; 2] = [Vec::new(), Vec::new()];
    let lvl = |out_avail, in_full| Level { out_avail, in_full, gas: 0, tick: 0, raw: 0, price: U256::ZERO };
    for ((x0, x1), ask) in a0.into_iter().zip(a1).zip(asks) {
        if x0.is_zero() || x1.is_zero() {
            continue;
        }
        if ask {
            sides[1 - base].push(lvl(x0, x1));
        } else {
            sides[base].push(lvl(x1, x0));
        }
    }
    Some(sides)
}

/// Что делает: книга на блоке `at` (номер или «latest») одним запросом Router.getLimitOrders; постоянное — `rule`.
/// Ошибки: узел, NotApplicable (ответ не по ABI или массивы разной длины).
pub(super) async fn load(ctx: &Ctx, f: &Family, m: Address, tokens: [Address; 2], rule: Rule, at: &Value) -> GatewayResult<LevelBook> {
    let Rule::Lighter { base, book_id, .. } = rule else { return Err(bad(ctx, NAME)) };
    let router = ctx.dex_addr("dex.quoter", f.id)?;
    let call = ILighter::getLimitOrdersCall { orderBookId: book_id };
    let [raw] = batch::read(ctx, [batch::view(at, router, call)]).await?;
    let sides = sides(&raw, base).ok_or_else(|| bad(ctx, NAME))?;
    Ok(LevelBook { market: m, tokens, sides, rule })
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
    ILighter::OrderBookCreated::decode_log_data(&log.inner.data).ok().map(|e| (e.orderBookAddress, e.token0, e.token1))
}
