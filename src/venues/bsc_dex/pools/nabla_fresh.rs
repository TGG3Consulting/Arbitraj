//! Файл: venues/bsc_dex/pools/nabla_fresh.rs
//! Что делает: решение 585 ч. 4 (ответ владельца А — торгуем только при свежей цене на цепи) — цена Nabla на блоке.
//! Источник цены обмена — адаптер роутера (Router.oracleAdapter() = dex.oracle; сверяет nabla.rs market). У Arbitrum это
//! 0x4497…6e3f — адаптер лент Chainlink (код прочитан 23.12.2026: getPriceFeed, getAssetPrice, вызов latestRoundData):
//! • check — getPriceFeed(актив) → (лента, предел возраста, знаков), лента.latestRoundData().updatedAt; запас = updatedAt +
//!   предел − время блока, решение — oracle_fresh::judge. Тот же предел держит сам адаптер: getAssetPrice старше него
//!   откатывается 0x19abf40e (симуляция времени блока 23.12.2026: 89 000 с — ответ, 91 000 с — откат, предел 90 000 с);
//! • prices — getAssetPrice обоих активов: 4-й аргумент квотера Portal.
//!
//! Кто вызывает: pools/nabla.rs load.
//! От чего зависит: nami_batch.rs, oracle_fresh.rs (judge, Feed). Настройки: dex.oracle, dex.oracle_fresh_margin_s [DEX].

use alloy_primitives::{Address, U256};
use serde_json::Value;

use super::super::ctx::Ctx;
use super::nami_batch as batch;
use super::oracle_fresh::{Feed, judge};
use crate::core::types::OracleStale;
use crate::gateway::errors::GatewayResult;

alloy::sol! {
    /// Адаптер лент Chainlink роутера Nabla (исходника нет — подписи по селекторам кода, ответы — запись узла).
    interface IFeedAdapter {
        function getPriceFeed(address asset) external view returns (address feed, uint48 maxAge, uint8 decimals);
        function getAssetPrice(address asset) external view returns (uint256);
    }
    /// Chainlink AggregatorV3Interface.
    interface IAggregator {
        function latestRoundData() external view returns (uint80 roundId, int256 answer, uint256 startedAt, uint256 updatedAt, uint80 answeredInRound);
    }
}

/// Что делает: свежесть цен обоих активов на блоке (см. шапку). Принимает: окружение, id DEX, активы, селектор и время
/// блока. Возвращает: None — свежие; Some — худшая лента. Ошибки: узел, ответ не по ABI, NotConfigured (dex.oracle).
pub(super) async fn check(ctx: &Ctx, id: &str, tokens: (Address, Address), at: &Value, time: u64) -> GatewayResult<Option<OracleStale>> {
    let adapter = ctx.dex_addr("dex.oracle", id)?;
    let (a, b) = (IFeedAdapter::getPriceFeedCall { asset: tokens.0 }, IFeedAdapter::getPriceFeedCall { asset: tokens.1 });
    let [ra, rb] = batch::read(ctx, [batch::view(at, adapter, a.clone()), batch::view(at, adapter, b.clone())]).await?;
    let (fa, fb) = (batch::decode(&ra, a)?, batch::decode(&rb, b)?);
    let round = IAggregator::latestRoundDataCall {};
    let [ta, tb] = batch::read(ctx, [batch::view(at, fa.feed, round.clone()), batch::view(at, fb.feed, round.clone())]).await?;
    let feeds = [
        Feed::new(format!("{:#x}", fa.feed), batch::decode(&ta, round.clone())?.updatedAt, fa.maxAge.to::<u64>()),
        Feed::new(format!("{:#x}", fb.feed), batch::decode(&tb, round)?.updatedAt, fb.maxAge.to::<u64>()),
    ];
    judge(ctx, id, feeds, time)
}

/// Что делает: цены активов у адаптера роутера на блоке. Принимает: как check. Возвращает: цены в порядке активов.
/// Ошибки: узел, откат адаптера (цена старше предела), ответ не по ABI.
pub(super) async fn prices(ctx: &Ctx, id: &str, tokens: (Address, Address), at: &Value) -> GatewayResult<(U256, U256)> {
    let adapter = ctx.dex_addr("dex.oracle", id)?;
    let (a, b) = (IFeedAdapter::getAssetPriceCall { asset: tokens.0 }, IFeedAdapter::getAssetPriceCall { asset: tokens.1 });
    let [ra, rb] = batch::read(ctx, [batch::view(at, adapter, a.clone()), batch::view(at, adapter, b.clone())]).await?;
    Ok((batch::decode(&ra, a)?, batch::decode(&rb, b)?))
}
