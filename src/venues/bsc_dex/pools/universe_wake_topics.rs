//! Файл: venues/bsc_dex/pools/universe_wake_topics.rs
//! Что делает: решение 563 (этап 2в DEX ↔ DEX, 4.1.2 проекта «пробуждение спящих по Mint»; суд по review-2c Б1) — темы
//! пробуждения спящих пулов вселенной: ТОЛЬКО события добавления ликвидности каждого вида. Подписка пробуждения идёт без
//! фильтра адреса (universe_wake.rs), поэтому тема, которую пул пишет на обмене, сделала бы её потоком всех сделок
//! сети. «Темы ликвидности» рынка (events::liquidity_topics) для этого не годятся целиком: у рынка ими будится
//! СВОЙ мелкий пул по адресу, и у части видов это обмен или Sync. Поэтому:
//! - Solidly / Solidly V1 / Aero Basic — Mint(address,uint256,uint256) пула (у рынка — Sync, пишется на каждом обмене);
//!   подпись Mint пула Solidly совпадает с Mint пары V2 (velodrome-finance contracts IPool.sol:
//!   «event Mint(address indexed sender, uint256 amount0, uint256 amount1)»);
//! - Ramses Legacy — Mint пары V2 (у рынка — V2 Sync);
//! - Balancer V1 — LOG_JOIN (у рынка ещё LOG_SWAP, LOG_EXIT и LOG_CALL);
//! - Uniswap V1 — AddLiquidity(address,uint256,uint256) (у рынка ещё TokenPurchase / EthPurchase — обмены);
//! - Metric OMM — LiquidityAdded пула (abi_metric.rs), Umbrae DLMM и DAMM — LiquidityAdded пары (umbrae_abi.rs) — решение
//!   620: подписи взяты из опубликованных исходников;
//! - Bancor 2.1 — LiquidityAdded конвертера (решение 620, universe_bancor.rs);
//! - без пробуждения: Bancor V3 и Carbon — не спят, подключаются без предотбора (universe_state.rs Direct); Rubicon — не берётся;
//!   Mint Club — Mint там обмен, а предотбор его пулов не оценивает (деньги у контракта облигаций) — docs/TASKS.md;
//! - прочие виды — темы ликвидности рынка (Mint V2/V3/Algebra/Elastic/DMM/Nomi/Smardex/Camelot, ModifyLiquidity V4 и
//!   Infinity CL, Mint Bin, AddLiquidity Curve/Saddle/Basin, BuyShares DODO, DepositedToBins LB, PoolAddLiquidity
//!   Maverick, Deposit Wombat/Shell, PositionUpdated Ekubo и др.) без тем Sync (V2 uint112 и Solidly uint256).
//!
//! Сторож — tests/dexdex_universe_wake.rs: ни одна тема пробуждения ни одного вида из config/first_run_dex.json не
//! является темой обмена (Swap всех видов, Sync, LOG_SWAP, TokenPurchase/EthPurchase, TokenExchange, DODOSwap,
//! Conversion/TokensTraded, Transfer, темы Metric).
//! Кто вызывает: pools/universe_wake.rs.
//! От чего зависит: pools/{events, families, family_variant, abi_v2v3, abi_solidly, balancer_v1}.rs.
//! Настройки: нет.

use alloy::sol_types::SolEvent;
use alloy_primitives::{B256, keccak256};

use super::abi_v2v3::IV2Pair;
use super::families::{Family, Proto};
use super::family_variant::Variant;

/// Темы пробуждения вида (см. шапку). Ошибок нет.
pub fn of(f: &Family) -> Vec<B256> {
    let v = f.variant;
    let v2_mint = || vec![IV2Pair::Mint::SIGNATURE_HASH];
    if v.umbrae() {
        return vec![super::umbrae::added_topic(v)];
    }
    if f.proto == Proto::MetricOmm {
        return vec![super::abi_metric::LIQUIDITY_ADDED];
    }
    if v == Variant::BancorLegacy {
        return vec![keccak256("LiquidityAdded(address,address,uint256,uint256,uint256)")];
    }
    if matches!(v, Variant::BancorV3 | Variant::MintClub | Variant::RubiconClassic | Variant::Carbon) {
        return Vec::new();
    }
    // Решение 585 ч. 4: Nabla — цена от оракула, тем ликвидности для пробуждения нет (как Metric); BrownFi — Mint пары
    // (BrownFiV2Pair / BrownFiV3Pair, Sourcify 42161: свои поля цены в событии).
    // Решение 585 ч. 4: книги — событие постановки заявки (Clober MakeOrder, Lighter LimitOrderCreated, Mangrove OfferWrite).
    if let Some(t) = super::books::events::topics(f) { return t.into_iter().take(1).collect(); }
    if v == Variant::Nabla {
        return Vec::new();
    }
    if v == Variant::BrownFiV2 {
        return vec![keccak256("Mint(address,uint256,uint256,uint256,uint256,address)")];
    }
    if v == Variant::BrownFiV3 {
        return vec![keccak256("Mint(address,uint256,uint256,uint256,uint256,uint256,address)")];
    }
    if v == Variant::BalancerV1 {
        return vec![super::balancer_v1::IBPool::LOG_JOIN::SIGNATURE_HASH];
    }
    if v == Variant::UniswapV1 {
        return vec![keccak256("AddLiquidity(address,uint256,uint256)")];
    }
    if v == Variant::RamsesLegacy || matches!(f.proto, Proto::Solidly | Proto::SolidlyV1 | Proto::AeroBasic) {
        return v2_mint();
    }
    let sync = [IV2Pair::Sync::SIGNATURE_HASH, super::abi_solidly::ISolidlyPool::Sync::SIGNATURE_HASH];
    super::events::liquidity_topics(f).into_iter().filter(|t| !sync.contains(t)).collect()
}
