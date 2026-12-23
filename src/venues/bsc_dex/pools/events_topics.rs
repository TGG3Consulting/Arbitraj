//! Файл: venues/bsc_dex/pools/events_topics.rs
//! Что делает: темы событий добавления ликвидности вида (liquidity_topics) — вынесено из events.rs (правило 200 строк,
//! Н9 критики 585 ч. 4); путь events::liquidity_topics сохранён реэкспортом.
//! Кто вызывает: pools/depth.rs, universe_wake_topics.rs, events.rs (реэкспорт).
//! От чего зависит: families.rs, events_*.rs, abi_v2v3.rs, abi_v4.rs.
//! Настройки: нет.

use alloy_primitives::B256;

use super::families::{Family, Proto};
use super::{events_algebra, events_algebra_dir, events_algebra_integral, events_balancer, events_balancer_v3, events_basin, events_camelot, events_crypto, events_curve, events_curve_ng, events_dmm, events_dodo, events_ekubo, events_elastic, events_fluid, events_izi, events_lb, events_lb20, events_maverick, events_metric, events_nomi, events_shell, events_smardex, events_solidly, events_stable_u, events_wombat};

/// topic0 событий добавления ликвидности — у пулов мельче dex.min_pool_liquidity_usd слушаются только они
/// (pools/depth.rs): V2 Mint (IUniswapV2Pair.sol, v2-core 6a9e7c97), V3 Mint (IPancakeV3PoolEvents.sol#L21-L62),
/// CL ModifyLiquidity (ICLPoolManager.sol, Uniswap IPoolManager.sol — bsc_v4.md, раздел 4), Bin Mint
/// (IBinPoolManager.sol#L88-L104). Ошибок нет.
pub fn liquidity_topics(f: &Family) -> Vec<B256> {
    use super::abi_v2v3::{IV2Pair, IV3Pool};
    use super::abi_v4::{IInfinityBin, IInfinityCl, IUniswapV4};
    use alloy::sol_types::SolEvent;
    match f.proto {
        _ if f.variant.umbrae()=>super::umbrae::topics(f.variant),
        _ if f.variant==super::family_variant::Variant::BalancerV1=>super::balancer_v1::topics(),
        _ if f.variant==super::family_variant::Variant::BancorLegacy=>vec![super::bancor_legacy::ILegacy::Conversion::SIGNATURE_HASH],
        _ if f.variant==super::family_variant::Variant::BancorV3=>vec![super::super::exec::bancor_v3_wallet::IBancorTrade::TokensTraded::SIGNATURE_HASH],
        _ if f.variant==super::family_variant::Variant::UniswapV1=>super::uniswap_v1::topics(),
        _ if f.variant==super::family_variant::Variant::RubiconClassic=>super::rubicon::topics(),
        _ if f.variant.book_levels()=>super::books::events::topics(f).unwrap_or_default(), // 585 ч. 4
        _ if f.variant==super::family_variant::Variant::Carbon => super::carbon_events::topics(),
        _ if f.variant==super::family_variant::Variant::MintClub => vec![super::mint_club::IBond::Transfer::SIGNATURE_HASH],
        _ if super::ramses::handles(f) => super::ramses::liquidity_topics(f),
        // Решение 585 ч. 4: Nabla — цена от оракула, перечитывание каждым блоком (тем ликвидности V2 у роутера нет);
        // BrownFi — свои Mint пары (universe_wake_topics.rs).
        _ if f.variant == super::family_variant::Variant::Nabla => Vec::new(),
        _ if f.variant.brownfi() => super::universe_wake_topics::of(f),
        Proto::V2 => vec![IV2Pair::Mint::SIGNATURE_HASH],
        Proto::PancakeV3 | Proto::UniswapV3 | Proto::Slipstream => {
            vec![IV3Pool::Mint::SIGNATURE_HASH]
        }
        Proto::InfinityCl => vec![IInfinityCl::ModifyLiquidity::SIGNATURE_HASH],
        Proto::UniswapV4 => vec![IUniswapV4::ModifyLiquidity::SIGNATURE_HASH],
        Proto::InfinityBin => vec![IInfinityBin::Mint::SIGNATURE_HASH],
        Proto::KyberElastic => events_elastic::liquidity_topics(),
        Proto::DodoDvm | Proto::DodoDpp | Proto::DodoDsp => events_dodo::liquidity_topics(),
        Proto::Algebra => events_algebra::liquidity_topics(),
        Proto::AlgebraIntegral => events_algebra_integral::liquidity_topics(),
        Proto::AlgebraDirFee => events_algebra_dir::liquidity_topics(),
        Proto::Solidly | Proto::SolidlyV1 | Proto::AeroBasic => events_solidly::liquidity_topics(),
        Proto::CurveStable => events_curve::liquidity_topics(),
        Proto::CurveNg => events_curve_ng::liquidity_topics(),
        Proto::CurveTwocrypto
        | Proto::CurveTricrypto
        | Proto::CurveCryptoV1
        | Proto::CurveTricryptoV1 => events_crypto::liquidity_topics(),
        Proto::NomiStable => events_nomi::liquidity_topics(),
        Proto::MetricOmm => events_metric::liquidity_topics(),
        Proto::IziSwap | Proto::BiswapV3 => events_izi::liquidity_topics(f.proto),
        Proto::KyberDmm => events_dmm::liquidity_topics(),
        Proto::Smardex => events_smardex::liquidity_topics(),
        Proto::BalancerV2 => events_balancer::liquidity_topics(),
        Proto::BalancerV3 => events_balancer_v3::liquidity_topics(),
        Proto::LbV21 | Proto::LbV22 => events_lb::liquidity_topics(),
        Proto::FluidT1 => events_fluid::liquidity_topics(),
        Proto::BasinWell => events_basin::liquidity_topics(),
        Proto::ShellProteus => events_shell::liquidity_topics(),
        Proto::CamelotV2 => events_camelot::liquidity_topics(),
        Proto::LbV20 => events_lb20::liquidity_topics(),
        Proto::Ekubo if f.variant==super::family_variant::Variant::EkuboV2 => vec![super::ekubo_v2::position_topic()],
        Proto::Ekubo => events_ekubo::liquidity_topics(),
        Proto::PancakeStable
        | Proto::ListaStable
        | Proto::SaddleStable
        | Proto::WooPP
        | Proto::Elfomo
        | Proto::BaiBai
        | Proto::Lunar
        | Proto::InfinityStable => events_stable_u::liquidity_topics(f.proto),
        Proto::Maverick => events_maverick::liquidity_topics(),
        Proto::Wombat => events_wombat::liquidity_topics(),
    }
}
