//! Файл: venues/bsc_dex/pools/clober_v1.rs
//! Что делает: решение 585 ч. 4 (группа 1) — постоянное рынка Clober V1 (clober-dex/core v1.1.0, README: Arbitrum
//! MarketFactory 0x24aC0938C010Fb520F1068e96d78E0458855111D), ABI и события; книгу читает clober_walk.rs:
//! • рынок подтверждён фабрикой: getMarketInfo(рынок).marketType ≠ NONE (CloberMarketFactory.sol), код фабрики —
//!   dex.factory_runtime_hash; пара рынка quoteToken / baseToken = пара пула;
//! • правило расчёта — Rule::Clober (quoteUnit, дополнения точности 10^(18 − decimals), takerFee) — неизменяемо.
//!
//! Кто вызывает: pools/{book_events, clober_walk, book_quote, universe_books}.rs.
//! От чего зависит: book_read.rs, nami_batch.rs, core/types/book_levels.rs.
//! Настройки: dex.factory, dex.factory_runtime_hash [DEX].
use alloy_primitives::{Address, U256};
use serde_json::Value;

use crate::core::types::book_levels::{Level, Rule};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::book_read::{self as br, bad};
use super::families::Family;
use super::nami_batch as batch;

pub(super) const NAME: &str = "Clober V1";

/// ABI Clober V1 (события фабрики — 10 полей: аллоу too_many_arguments только здесь).
pub(super) mod abi {
    #![allow(clippy::too_many_arguments)]
    alloy::sol! {
        interface IClober {
            struct MarketInfo { address host; uint8 marketType; uint128 a; uint128 factor; address futureHost; }
            function getMarketInfo(address market) external view returns (MarketInfo memory);
            function quoteToken() external view returns (address);
            function baseToken() external view returns (address);
            function quoteUnit() external view returns (uint256);
            function takerFee() external view returns (uint24);
                function bestPriceIndex(bool isBid) external view returns (uint16);
            function getDepth(bool isBid, uint16 priceIndex) external view returns (uint64);
            function indexToPrice(uint16 priceIndex) external view returns (uint256);
            function getExpectedAmount(uint16 limitPriceIndex, uint64 rawAmount, uint256 baseAmount, uint8 options) external view returns (uint256, uint256);
            function decimals() external view returns (uint8);
            event TakeOrder(address indexed sender, address indexed user, uint16 priceIndex, uint64 rawAmount, uint8 options);
            event MakeOrder(address indexed sender, address indexed user, uint64 rawAmount, uint32 claimBounty, uint256 orderIndex, uint16 priceIndex, uint8 options);
            event CancelOrder(address indexed user, uint64 rawAmount, uint256 orderIndex, uint16 priceIndex, bool isBid);
            event CreateVolatileMarket(address indexed market, address orderToken, address quoteToken, address baseToken, uint256 quoteUnit, uint256 nonce, int24 makerFee, uint24 takerFee, uint128 a, uint128 r);
            event CreateStableMarket(address indexed market, address orderToken, address quoteToken, address baseToken, uint256 quoteUnit, uint256 nonce, int24 makerFee, uint24 takerFee, uint128 a, uint128 d);
        }
    }
}
use abi::IClober;

/// Вызов view-квотера getExpectedAmount (предел индекса, raw, база, опции — OrderBook.sol L179). Ошибок нет.
pub(super) fn expected(limit: u16, raw: u64, base: U256, options: u8) -> IClober::getExpectedAmountCall {
    IClober::getExpectedAmountCall { limitPriceIndex: limit, rawAmount: raw, baseAmount: base, options }
}

/// Постоянное рынка (фон, один раз на настройки — pools/book_events.rs rule): код фабрики, рынок у фабрики, пара,
/// quoteUnit, takerFee (immutable в OrderBook.sol L51-L55), decimals монет. Ошибки: NotApplicable, NotConfigured, узел.
pub(super) async fn fixed(ctx: &Ctx, f: &Family, m: Address, pair: (Address, Address), at: &Value) -> GatewayResult<Rule> {
    let factory = ctx.dex_addr("dex.factory", f.id)?;
    let (info, quote, base) = (IClober::getMarketInfoCall { market: m }, IClober::quoteTokenCall {}, IClober::baseTokenCall {});
    let (unit, fee, dec) = (IClober::quoteUnitCall {}, IClober::takerFeeCall {}, IClober::decimalsCall {});
    let calls = [
        batch::view(at, factory, info.clone()),
        batch::view(at, m, quote.clone()),
        batch::view(at, m, base.clone()),
        batch::view(at, m, unit.clone()),
        batch::view(at, m, fee.clone()),
        batch::view(at, pair.0, dec.clone()),
        batch::view(at, pair.1, dec.clone()),
    ];
    let (_, [i, q, b, u, t, d0, d1]) = tokio::try_join!(br::role(ctx, f, "dex.factory", "dex.factory_runtime_hash", at), batch::read(ctx, calls))?;
    let (quote, base) = (batch::decode(&q, quote)?, batch::decode(&b, base)?);
    let quote_unit = batch::decode(&u, unit)?;
    if batch::decode(&i, info)?.marketType == 0 || super::discover::sorted(quote, base) != pair || quote_unit.is_zero() {
        return Err(bad(ctx, NAME));
    }
    let mut comp = [U256::ZERO; 2];
    for (c, d) in comp.iter_mut().zip([d0, d1]) {
        let left = 18u8.checked_sub(batch::decode(&d, dec.clone())?).ok_or_else(|| bad(ctx, NAME))?;
        *c = U256::from(10u8).pow(U256::from(left));
    }
    Ok(Rule::Clober { quote: usize::from(pair.1 == quote), quote_unit, comp, taker_fee: batch::decode(&t, fee)?.to::<u32>() })
}

/// Уровень целиком тем же правилом, что расчёт (levels_fill.rs clober): rawToQuote и rawToBase — выход вниз, вход базы
/// вверх. None — цена 0. Ошибок нет.
pub(super) fn level(rule: &Rule, input_quote: bool, (raw, price): (u64, U256)) -> Option<Level> {
    let Rule::Clober { quote: q, quote_unit, comp, .. } = rule else { return None };
    let cash = U256::from(raw) * quote_unit;
    let num = cash * U256::from(1_000_000_000_000_000_000u64) * comp[*q];
    let den = comp[1 - q] * price;
    if den.is_zero() {
        return None;
    }
    let (in_full, out_avail) = if input_quote { (cash, num / den) } else { (num.div_ceil(den), cash) };
    Some(Level { out_avail, in_full, gas: 0, tick: 0, raw, price })
}

/// Темы событий книги (заявка поставлена, взята, отменена) — перечитать книгу (pools/book_events.rs). Ошибок нет.
pub(super) fn topics() -> Vec<alloy_primitives::B256> {
    use alloy::sol_types::SolEvent;
    vec![IClober::MakeOrder::SIGNATURE_HASH, IClober::TakeOrder::SIGNATURE_HASH, IClober::CancelOrder::SIGNATURE_HASH]
}

/// Темы создания рынка фабрикой (хвост вселенной — pools/universe_books.rs). Ошибок нет.
pub(super) fn created_topics() -> [alloy_primitives::B256; 2] {
    use alloy::sol_types::SolEvent;
    [IClober::CreateVolatileMarket::SIGNATURE_HASH, IClober::CreateStableMarket::SIGNATURE_HASH]
}

/// Рынок и пара из лога создания (CreateVolatileMarket / CreateStableMarket). None — не этот лог. Ошибок нет.
pub(super) fn created(log: &alloy::rpc::types::Log) -> Option<(Address, Address, Address)> {
    use alloy::sol_types::SolEvent;
    if let Ok(e) = IClober::CreateVolatileMarket::decode_log_data(&log.inner.data) {
        return Some((e.market, e.quoteToken, e.baseToken));
    }
    IClober::CreateStableMarket::decode_log_data(&log.inner.data).ok().map(|e| (e.market, e.quoteToken, e.baseToken))
}
