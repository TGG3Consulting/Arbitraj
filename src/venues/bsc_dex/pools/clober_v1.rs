//! Файл: venues/bsc_dex/pools/clober_v1.rs
//! Что делает: решение 585 ч. 4 (группа 1) — чтение книги Clober V1 (clober-dex/core v1.1.0, README: Arbitrum
//! MarketFactory 0x24aC0938C010Fb520F1068e96d78E0458855111D) одним блоком в PoolState::Levels:
//! • рынок подтверждён фабрикой: getMarketInfo(рынок).marketType ≠ NONE (CloberMarketFactory.sol), код фабрики —
//!   dex.factory_runtime_hash; пара рынка quoteToken / baseToken = пара пула;
//! • уровни: bestPriceIndex(isBid) и окна getDepth(isBid, индекс) по dex.load_batch индексов (asks — вверх, bids — вниз,
//!   OrderBook.sol L489-L515), цена — indexToPrice; чтение идёт, пока сумма уровней не сойдётся с полной стороной книги
//!   getExpectedAmount (L179-L235) — книга прочитана целиком или ошибка;
//! • правило расчёта — Rule::Clober (quoteUnit, дополнения точности 10^(18 − decimals), takerFee).
//! Кто вызывает: pools/load.rs (Variant::CloberV1), pools/verify_stable_u.rs (verify).
//! От чего зависит: book_read.rs, nami_batch.rs, core/types/book_levels.rs.
//! Настройки: dex.factory, dex.factory_runtime_hash, dex.load_batch [DEX].
use alloy_primitives::{Address, U256};
use serde_json::Value;

use crate::core::types::book_levels::{Level, LevelBook, Rule};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::book_read::{self as br, bad};
use super::families::Family;
use super::nami_batch as batch;
use super::verify::{Candidate, Verdict};

const NAME: &str = "Clober V1";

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
            function isEmpty(bool isBid) external view returns (bool);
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

/// Условие «сторона прочитана целиком» по уже найденным уровням (индекс, raw).
type Fits<'a> = &'a (dyn Fn(&[(u16, u64)]) -> bool + Sync);

/// Уровни одной стороны: (индекс, raw) непустых уровней по порядку исполнения. Окна по dex.load_batch, пока сумма
/// не сойдётся с `fits` (полная сторона книги). Ошибки: NotApplicable (книга не сошлась), узел.
async fn side(ctx: &Ctx, f: &Family, m: Address, bid: bool, at: &Value, fits: Fits<'_>) -> GatewayResult<Vec<(u16, u64)>> {
    let mut got = Vec::new();
    if br::one(ctx, at, m, IClober::isEmptyCall { isBid: bid }).await? {
        return Ok(got);
    }
    let window = ctx.dex_int("dex.load_batch", f.id)?.max(1) as i32;
    let mut idx = i32::from(br::one(ctx, at, m, IClober::bestPriceIndexCall { isBid: bid }).await?);
    while !fits(&got) {
        let span: Vec<u16> = (0..window).map(|k| if bid { idx - k } else { idx + k }).filter(|i| (0..=i32::from(u16::MAX)).contains(i)).map(|i| i as u16).collect();
        if span.is_empty() {
            return Err(bad(ctx, NAME));
        }
        let calls = span.iter().map(|&i| batch::view(at, m, IClober::getDepthCall { isBid: bid, priceIndex: i })).collect();
        for (i, raw) in span.iter().zip(br::many(ctx, f, calls).await?) {
            let d = batch::decode(&raw, IClober::getDepthCall { isBid: bid, priceIndex: *i })?;
            if d > 0 {
                got.push((*i, d));
            }
        }
        idx = if bid { idx - window } else { idx + window };
    }
    Ok(got)
}

/// Что делает: книга рынка `m` пары `pair` на блоке `at` (см. шапку). Возвращает: LevelBook. Ошибки: NotApplicable
/// (рынок не подтверждён, книга не сошлась), NotConfigured, узел.
pub(super) async fn load(ctx: &Ctx, f: &Family, m: Address, pair: (Address, Address), at: &Value) -> GatewayResult<LevelBook> {
    let epoch = ctx.settings.generation();
    let factory = br::role(ctx, f, "dex.factory", "dex.factory_runtime_hash", at).await?;
    let info = br::one(ctx, at, factory, IClober::getMarketInfoCall { market: m }).await?;
    let (quote, base) = (br::one(ctx, at, m, IClober::quoteTokenCall {}).await?, br::one(ctx, at, m, IClober::baseTokenCall {}).await?);
    let tokens = [pair.0, pair.1];
    if info.marketType == 0 || super::discover::sorted(quote, base) != pair {
        return Err(bad(ctx, NAME));
    }
    let q = usize::from(tokens[1] == quote);
    let qu = br::one(ctx, at, m, IClober::quoteUnitCall {}).await?;
    let fee = br::one(ctx, at, m, IClober::takerFeeCall {}).await?.to::<u32>();
    let mut comp = [U256::ZERO; 2];
    for (k, t) in tokens.iter().enumerate() {
        let d = br::one(ctx, at, *t, IClober::decimalsCall {}).await?;
        comp[k] = U256::from(10u8).pow(U256::from(18u8.checked_sub(d).ok_or_else(|| bad(ctx, NAME))?));
    }
    let rule = Rule::Clober { quote: q, quote_unit: qu, comp, taker_fee: fee };
    // Полная сторона: asks — getExpectedAmount(0xFFFF, uint64 max, 0, bid|expendInput) = (Σ raw·qu, …);
    // bids — (0, uint64 max / 2, 0, ask, !expendInput) = (…, Σ raw·qu − комиссия вверх).
    let ask_all = br::one(ctx, at, m, IClober::getExpectedAmountCall { limitPriceIndex: u16::MAX, rawAmount: u64::MAX, baseAmount: U256::ZERO, options: 3 }).await?._0;
    let bid_all = br::one(ctx, at, m, IClober::getExpectedAmountCall { limitPriceIndex: 0, rawAmount: u64::MAX / 2, baseAmount: U256::ZERO, options: 0 }).await?._1;
    let sum = |v: &[(u16, u64)]| v.iter().fold(U256::ZERO, |s, (_, r)| s + U256::from(*r) * qu);
    let net = |s: U256| s - (s * U256::from(fee)).div_ceil(U256::from(1_000_000u64));
    let asks = side(ctx, f, m, false, at, &|v| sum(v) == ask_all).await?;
    let bids = side(ctx, f, m, true, at, &|v| net(sum(v)) == bid_all).await?;
    let mut sides: [Vec<Level>; 2] = [Vec::new(), Vec::new()];
    // Вход котируемой — берёт asks; вход базы — bids.
    for (input, list) in [(q, asks), (1 - q, bids)] {
        let calls = list.iter().map(|(i, _)| batch::view(at, m, IClober::indexToPriceCall { priceIndex: *i })).collect();
        for ((i, raw), p) in list.iter().zip(br::many(ctx, f, calls).await?) {
            let price = batch::decode(&p, IClober::indexToPriceCall { priceIndex: *i })?;
            // Весь уровень тем же правилом, что расчёт (levels_fill.rs clober): rawToQuote и rawToBase (выход вниз,
            // вход базы вверх).
            let cash = U256::from(*raw) * qu;
            let num = cash * U256::from(1_000_000_000_000_000_000u64) * comp[q];
            let den = comp[1 - q] * price;
            if den.is_zero() {
                return Err(bad(ctx, NAME));
            }
            let (in_full, out_avail) = if input == q { (cash, num / den) } else { (num.div_ceil(den), cash) };
            sides[input].push(Level { out_avail, in_full, gas: 0, tick: 0, raw: *raw, price });
        }
    }
    if epoch != ctx.settings.generation() {
        return Err(super::super::settings_epoch::moved(ctx));
    }
    Ok(LevelBook { market: m, tokens, sides, rule })
}

/// Что делает: проверка кандидата (рынок Clober пары). Возвращает: итог. Ошибок нет.
pub(super) async fn verify(ctx: &Ctx, c: &Candidate) -> Verdict {
    br::verify(ctx, c, NAME, |m, pair, at| Box::pin(async move { load(ctx, c.family, m, pair, &at).await })).await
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
