//! Файл: venues/bsc_dex/pools/nabla_load.rs
//! Что делает: решение 585 ч. 4 (ответ владельца А — торгуем только при свежей цене на цепи) — состояние пары Nabla на
//! блоке за два обращения к узлу (oracle_read.rs):
//! • постоянное (fixed, до смены своих настроек OWN — решение 612; перед ордером не читается): пара и Portal проверены (nabla.rs market), код модуля dex.router =
//!   dex.module_runtime_hashes, ленты активов;
//! • каждой пачкой: Router.oracleAdapter(), poolByAsset обоих активов, getPriceFeed(актив) → (лента, предел возраста,
//!   знаков), лента.latestRoundData().updatedAt; адаптер, пул или лента сменились — StaleData, постоянное читается заново.
//!   Запас = updatedAt + предел − время блока, решение — oracle_fresh::judge. У Arbitrum адаптер 0x4497…6e3f — ленты
//!   Chainlink (код прочитан 23.12.2026); тот же предел держит он сам: getAssetPrice старше него откатывается 0x19abf40e;
//! • точка лесенки — NablaModule.quote (квотер Portal с ценами адаптера, quote/oracle_module.rs); откат — точки нет.
//!
//! Кто вызывает: pools/oracle_fresh.rs load. От чего зависит: nabla.rs, nabla_idle.rs, oracle_read.rs, oracle_fresh.rs,
//! direct_module.rs, market_rule.rs, books/before_order.rs. Настройки: OWN, dex.oracle_fresh_margin_s, dex.pmm_ladder_usd [DEX].

use std::sync::LazyLock;

use alloy_primitives::Address;
use serde_json::{Value, json};

use super::super::ctx::Ctx;
use super::super::tokens::Tokens;
use super::books::before_order;
use super::families::Family;
use super::market_rule::{self, Memory};
use super::nabla::{self, INabla};
use super::nami_batch as batch;
use super::oracle_fresh::{Feed, judge};
use super::oracle_read::Market;
use super::registry::Registry;
use crate::core::types::PoolState;
use crate::gateway::errors::{ErrorCode, GatewayResult};

alloy::sol! {
    /// Адаптер лент Chainlink роутера Nabla (исходника нет — подписи по селекторам кода, ответы — запись узла).
    interface IFeedAdapter {
        function getPriceFeed(address asset) external view returns (address feed, uint48 maxAge, uint8 decimals);
    }
    /// Chainlink AggregatorV3Interface.
    interface IAggregator {
        function latestRoundData() external view returns (uint80 roundId, int256 answer, uint256 startedAt, uint256 updatedAt, uint80 answeredInRound);
    }
}

/// Ключ постоянного: площадка, id DEX, роутер, пара.
type Key = (&'static str, &'static str, Address, (Address, Address));

/// Проверенная пара: ленты активов.
static FIXED: LazyLock<Memory<Key, [Address; 2]>> = LazyLock::new(Memory::new);
/// Настройки DEX, от которых зависит постоянное: nabla.rs market и direct_module.rs verify_code.
const OWN: [&str; 7] =
    ["dex.kind", "dex.factory", "dex.factory_runtime_hash", "dex.pmm_pool", "dex.oracle", "dex.router", "dex.module_runtime_hashes"];

/// Ленты активов проверенной пары (см. шапку): из памяти или полной проверкой. Ошибки: пара не подтверждена, узел,
/// NoRoute — перед ордером их нет в памяти.
async fn fixed(ctx: &Ctx, m: &Market<'_>, key: Key, adapter: Address) -> GatewayResult<[Address; 2]> {
    let own = || market_rule::own(ctx, m.f.id, &OWN, &[]);
    let now = own();
    if let Some(feeds) = FIXED.get(&key, &now) {
        return Ok(feeds);
    }
    before_order::constant(ctx, m.f.id)?;
    let at = super::nami::block(ctx, &m.tag).await?;
    let module = ctx.dex_addr("dex.router", m.f.id)?;
    tokio::try_join!(nabla::market(ctx, m.f, m.pool, m.tokens, &at), super::direct_module::verify_code(ctx, m.f.id, module, &at))?;
    let (a, b) = (IFeedAdapter::getPriceFeedCall { asset: m.tokens.0 }, IFeedAdapter::getPriceFeedCall { asset: m.tokens.1 });
    let [ra, rb] = batch::read(ctx, [batch::view(&at, adapter, a.clone()), batch::view(&at, adapter, b.clone())]).await?;
    let feeds = [batch::decode(&ra, a)?.feed, batch::decode(&rb, b)?.feed];
    FIXED.put(ctx, key, (now, own()), feeds)?;
    Ok(feeds)
}

/// Что делает: состояние пары на блоке (см. шапку). Принимает: окружение, монеты, реестр, вид, роутер, токены (по
/// возрастанию), встречный, блок. Возвращает: OraclePmm. Ошибки: узел, NotApplicable, NotConfigured, StaleData.
#[allow(clippy::too_many_arguments)]
pub(super) async fn load(ctx: &Ctx, tokens: &Tokens, reg: &Registry, f: &Family, router: Address, pool: (Address, Address),
    counter: Address, block: u64) -> GatewayResult<PoolState> {
    let generation = ctx.settings.generation();
    let m = Market { f, pool: router, tokens: pool, counter, tag: super::super::node::call::block_tag(block) };
    let (adapter, key) = (ctx.dex_addr("dex.oracle", f.id)?, (ctx.place.id, f.id, router, pool));
    let feeds = fixed(ctx, &m, key, adapter).await?;
    let sizes = m.sizes(ctx, tokens, reg).await?;
    let tag: Value = json!(m.tag);
    let (orc, round) = (INabla::oracleAdapterCall {}, IAggregator::latestRoundDataCall {});
    let pools = [pool.0, pool.1].map(|asset| INabla::poolByAssetCall { asset });
    let asks = [pool.0, pool.1].map(|asset| IFeedAdapter::getPriceFeedCall { asset });
    let mut facts = vec![batch::view(&tag, router, orc.clone())];
    for ((p, a), feed) in pools.iter().zip(&asks).zip(feeds) {
        facts.push(batch::view(&tag, router, p.clone()));
        facts.push(batch::view(&tag, adapter, a.clone()));
        facts.push(batch::view(&tag, feed, round.clone()));
    }
    let r = m.round(ctx, facts, &sizes.buys).await?;
    let mut same = batch::decode(&r.facts[0], orc)? == adapter;
    let mut ages = Vec::with_capacity(2);
    for (i, (p, a)) in pools.into_iter().zip(asks).enumerate() {
        let feed = batch::decode(&r.facts[2 + 3 * i], a)?;
        same &= !batch::decode(&r.facts[1 + 3 * i], p)?.is_zero() && feed.feed == feeds[i];
        let time = batch::decode(&r.facts[3 + 3 * i], round.clone())?.updatedAt;
        ages.push(Feed::new(format!("{:#x}", feed.feed), time, feed.maxAge.to::<u64>()));
    }
    if !same {
        FIXED.forget(&key);
        return Err(ctx.err(ErrorCode::StaleData, "Nabla: адаптер цен, пул актива или лента роутера сменились — пара проверяется заново"));
    }
    let stale = judge(ctx, f.id, ages, r.time)?;
    let state = m.finish(ctx, stale, r.bought, sizes.sells, generation).await?;
    if let PoolState::OraclePmm(d) = &state
        && d.stale.is_none()
    {
        let refused = "квотер Portal откатил все суммы лесенки (предел покрытия пула)";
        super::nabla_idle::note(ctx, f.id, pool, (!d.feasible).then(|| refused.to_string()));
    }
    Ok(state)
}
