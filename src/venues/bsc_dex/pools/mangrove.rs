//! Файл: venues/bsc_dex/pools/mangrove.rs
//! Что делает: решение 585 ч. 4 (группа 1) — чтение книги Mangrove v2 одним блоком в PoolState::Levels. Адреса —
//! @mangrovedao/mangrove-deployments 2.2.4-6 (Arbitrum: Mangrove 2.0.1 0x109d9CDFA4aC534354873EF634EF63C235F93f61,
//! MgvReader 2.1.0 0x7E108d7C9CADb03E026075Bf242aC2353d0D1875); исходник — mangrove-core v2.0.1 (src/periphery/MgvReader.sol,
//! src/core/MgvOfferTaking.sol).
//! • роли: ядро Mangrove — dex.factory (+ dex.factory_runtime_hash), MgvReader — dex.quoter (+ dex.quoter_runtime_hash),
//!   MGV() читателя = ядро; рынок пула — PoolRef::Multi{ядро, пара}; tickSpacing — единственный открытый рынок пары
//!   в openMarkets(false) читателя (несколько tickSpacing у пары — отказ с причиной: ссылка пула их не различает);
//! • офферы стороны (вход tokens[i] — список outbound = tokens[1 − i], inbound = tokens[i]): offerList(olKey, 0,
//!   maxRecursionDepth) — лучший первым; wants = inboundFromOutboundUp(tick, gives) (quote/levels_tick.rs); газ оффера —
//!   gasreq + kilo_offer_gasbase·1000 (OfferDetailUnpacked); сторона неактивна (localUnpacked.active = нет) — пуста;
//!   ядро dead (globalUnpacked) — книга пуста;
//! • правило — Rule::Mangrove (tickSpacing, maxRecursionDepth, fee каждой стороны).
//! Кто вызывает: pools/load.rs, pools/verify_stable_u.rs, pools/universe_books.rs (markets).
//! От чего зависит: book_read.rs, quote/levels_tick.rs, core/types/book_levels.rs.
//! Настройки: dex.factory, dex.factory_runtime_hash, dex.quoter, dex.quoter_runtime_hash [DEX].
use alloy_primitives::{Address, U256};
use serde_json::Value;

use crate::core::types::book_levels::{Level, LevelBook, Rule};
use crate::gateway::errors::GatewayResult;

use super::super::ctx::Ctx;
use super::book_read::{self as br, bad};
use super::families::Family;
use super::verify::{Candidate, Verdict};

const NAME: &str = "Mangrove";

alloy::sol! {
    interface IMgvReader {
        struct OLKey { address outbound_tkn; address inbound_tkn; uint256 tickSpacing; }
        struct Market { address tkn0; address tkn1; uint256 tickSpacing; }
        struct LocalUnpacked { bool active; uint256 fee; uint256 density; uint256 binPosInLeaf; uint256 level3; uint256 level2; uint256 level1; uint256 root; uint256 kilo_offer_gasbase; bool lock; uint256 last; }
        struct MarketConfig { LocalUnpacked config01; LocalUnpacked config10; }
        struct GlobalUnpacked { address monitor; bool useOracle; bool notify; uint256 gasprice; uint256 gasmax; bool dead; uint256 maxRecursionDepth; uint256 maxGasreqForFailingOffers; }
        struct OfferUnpacked { uint256 prev; uint256 next; int256 tick; uint256 gives; }
        struct OfferDetailUnpacked { address maker; uint256 gasreq; uint256 kilo_offer_gasbase; uint256 gasprice; }
        function MGV() external view returns (address);
        function openMarkets(bool withConfig) external view returns (Market[] memory, MarketConfig[] memory);
        function globalUnpacked() external view returns (GlobalUnpacked memory);
        function localUnpacked(OLKey memory olKey) external view returns (LocalUnpacked memory);
        struct VolumeData { uint256 totalGot; uint256 totalGave; uint256 totalGasreq; }
        function simulateMarketOrderByVolume(OLKey memory olKey, uint256 takerWants, uint256 takerGives, bool fillWants) external view returns (VolumeData[] memory);
        function offerList(OLKey memory olKey, uint256 fromId, uint256 maxOffers) external view returns (uint256, uint256[] memory, OfferUnpacked[] memory, OfferDetailUnpacked[] memory);
        event OfferWrite(bytes32 indexed olKeyHash, address indexed maker, int256 tick, uint256 gives, uint256 gasprice, uint256 gasreq, uint256 id);
        event OfferRetract(bytes32 indexed olKeyHash, address indexed maker, uint256 id, bool deprovision);
        event OfferSuccess(bytes32 indexed olKeyHash, address indexed taker, uint256 indexed id, uint256 takerWants, uint256 takerGives);
        event OfferFail(bytes32 indexed olKeyHash, address indexed taker, uint256 indexed id, uint256 takerWants, uint256 takerGives, uint256 penalty, bytes32 mgvData);
    }
}

/// Открытые рынки читателя (tkn0, tkn1, tickSpacing). Ошибки: узел, ответ не по ABI.
pub(super) async fn markets(ctx: &Ctx, reader: Address, at: &Value) -> GatewayResult<Vec<(Address, Address, U256)>> {
    let r = br::one(ctx, at, reader, IMgvReader::openMarketsCall { withConfig: false }).await?;
    Ok(r._0.into_iter().map(|m| (m.tkn0, m.tkn1, m.tickSpacing)).collect())
}

/// Квотер MgvReader.simulateMarketOrderByVolume(OLKey(выход, вход, tickSpacing), 0, вход, false): totalGot последней
/// строки (за комиссией). Ошибки: узел, ответ не по ABI; пустой ответ — NoRoute.
pub(super) async fn simulate(ctx: &Ctx, reader: Address, (out, inp, ts): (Address, Address, U256), amount: U256, at: &Value) -> GatewayResult<U256> {
    let key = IMgvReader::OLKey { outbound_tkn: out, inbound_tkn: inp, tickSpacing: ts };
    let call = IMgvReader::simulateMarketOrderByVolumeCall { olKey: key, takerWants: U256::ZERO, takerGives: amount, fillWants: false };
    let rows = br::one(ctx, at, reader, call).await?;
    rows.last().map(|r| r.totalGot).ok_or_else(|| ctx.err(crate::gateway::errors::ErrorCode::NoRoute, "Mangrove: книга не исполняет сумму"))
}

/// Что делает: книга пары `pair` ядра `core` на блоке `at` (см. шапку). Возвращает: LevelBook. Ошибки: NotApplicable
/// (роли, рынок пары не единственный или не открыт, тик вне диапазона), NotConfigured, узел.
pub(super) async fn load(ctx: &Ctx, f: &Family, core: Address, pair: (Address, Address), at: &Value) -> GatewayResult<LevelBook> {
    let epoch = ctx.settings.generation();
    let mgv = br::role(ctx, f, "dex.factory", "dex.factory_runtime_hash", at).await?;
    let reader = br::role(ctx, f, "dex.quoter", "dex.quoter_runtime_hash", at).await?;
    if mgv != core || br::one(ctx, at, reader, IMgvReader::MGVCall {}).await? != mgv {
        return Err(bad(ctx, NAME));
    }
    let ts: Vec<U256> = markets(ctx, reader, at).await?.into_iter().filter(|(a, b, _)| super::discover::sorted(*a, *b) == pair).map(|m| m.2).collect();
    let [tick_spacing] = ts.as_slice() else { return Err(bad(ctx, NAME)) };
    let g = br::one(ctx, at, reader, IMgvReader::globalUnpackedCall {}).await?;
    let max_offers = u32::try_from(g.maxRecursionDepth).map_err(|_| bad(ctx, NAME))?;
    let tokens = [pair.0, pair.1];
    let (mut sides, mut fee_bps): ([Vec<Level>; 2], [u32; 2]) = ([Vec::new(), Vec::new()], [0; 2]);
    for (i, (side, fee)) in sides.iter_mut().zip(fee_bps.iter_mut()).enumerate() {
        let key = IMgvReader::OLKey { outbound_tkn: tokens[1 - i], inbound_tkn: tokens[i], tickSpacing: *tick_spacing };
        let local = br::one(ctx, at, reader, IMgvReader::localUnpackedCall { olKey: key.clone() }).await?;
        *fee = u32::try_from(local.fee).map_err(|_| bad(ctx, NAME))?;
        if g.dead || !local.active {
            continue;
        }
        let list = br::one(ctx, at, reader, IMgvReader::offerListCall { olKey: key, fromId: U256::ZERO, maxOffers: g.maxRecursionDepth }).await?;
        for (o, d) in list._2.iter().zip(&list._3) {
            let tick = o.tick.to_string().parse::<i32>().map_err(|_| bad(ctx, NAME))?;
            let in_full = super::super::quote::levels_tick::inbound_up(tick, o.gives).ok_or_else(|| bad(ctx, NAME))?;
            let gas = d.gasreq.saturating_add(d.kilo_offer_gasbase.saturating_mul(U256::from(1000u16)));
            side.push(Level { out_avail: o.gives, in_full, gas: u64::try_from(gas).map_err(|_| bad(ctx, NAME))?, tick, raw: 0, price: U256::ZERO });
        }
    }
    if epoch != ctx.settings.generation() {
        return Err(super::super::settings_epoch::moved(ctx));
    }
    Ok(LevelBook { market: core, tokens, sides, rule: Rule::Mangrove { tick_spacing: *tick_spacing, max_offers, fee_bps } })
}

/// Что делает: проверка кандидата (ядро Mangrove, рынок пары). Возвращает: итог. Ошибок нет.
pub(super) async fn verify(ctx: &Ctx, c: &Candidate) -> Verdict {
    br::verify(ctx, c, NAME, |m, pair, at| Box::pin(async move { load(ctx, c.family, m, pair, &at).await })).await
}

/// Темы событий офферов ядра (запись, снятие, исполнение, сбой) — перечитать книгу. Ошибок нет.
pub(super) fn topics() -> Vec<alloy_primitives::B256> {
    use alloy::sol_types::SolEvent;
    let with_data = [
        "OfferSuccessWithPosthookData(bytes32,address,uint256,uint256,uint256,bytes32)",
        "OfferFailWithPosthookData(bytes32,address,uint256,uint256,uint256,uint256,bytes32,bytes32)",
    ]
    .map(alloy_primitives::keccak256);
    [IMgvReader::OfferWrite::SIGNATURE_HASH, IMgvReader::OfferRetract::SIGNATURE_HASH, IMgvReader::OfferSuccess::SIGNATURE_HASH, IMgvReader::OfferFail::SIGNATURE_HASH]
        .into_iter()
        .chain(with_data)
        .collect()
}

/// Тема исполнения оффера (сверка события пробы — check/emitter.rs через book_events.rs). Ошибок нет.
pub(super) fn success_topic() -> alloy_primitives::B256 {
    use alloy::sol_types::SolEvent;
    IMgvReader::OfferSuccess::SIGNATURE_HASH
}
