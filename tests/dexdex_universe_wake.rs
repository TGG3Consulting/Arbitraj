//! Файл: tests/dexdex_universe_wake.rs
//! Что проверяет: решение 563, этап 2в DEX ↔ DEX, суд по review-2c Б1 — сторож тем пробуждения спящих пулов вселенной
//! (pools/universe_wake_topics.rs): подписка пробуждения идёт без фильтра адреса, поэтому
//! 1. ни одна тема пробуждения ни одного вида из config/first_run_dex.json (все DEX сетей BSC, Base, Ethereum) не
//!    является темой обмена: Swap всех видов (V2, V3/Algebra/Elastic, PancakeSwap V3, V4, Infinity CL и Bin, Balancer V2,
//!    LB, Wombat), Sync (V2 и Solidly), LOG_SWAP Balancer V1, TokenPurchase/EthPurchase Uniswap V1, TokenExchange Curve,
//!    DODOSwap, Conversion/TokensTraded Bancor, Transfer ERC-20; у видов Metric OMM тем пробуждения нет вовсе (их темы
//!    у рынка — и обмены);
//! 2. у видов, где у рынка тема ликвидности — обмен или Sync, пробуждение — настоящее добавление ликвидности: Solidly /
//!    Aero Basic — Mint пула (подпись как у V2), Balancer V1 — LOG_JOIN, Uniswap V1 — AddLiquidity;
//! 3. виды, у которых у рынка есть темы ликвидности (кроме исключённых: Metric, Bancor, Carbon, Mint Club, Rubicon,
//!    Umbrae), тем пробуждения не теряют.
//!
//! Подписи событий — канонические строки ABI (keccak256 считается здесь, независимо от кода):
//! IUniswapV2Pair.sol, IUniswapV3PoolEvents.sol, IPancakeV3Pool, IPoolManager.sol (v4-core), ICLPoolManager.sol /
//! IBinPoolManager.sol (infinity-core), IVault.sol (Balancer V2), BPool.sol (Balancer V1), uniswap_exchange.vy (V1),
//! Curve StableSwap (TokenExchange), DODO V2 (DODOSwap), velodrome IPool.sol (Sync, Mint).
//! Кто вызывает: cargo test.
//! От чего зависит: config/first_run_dex.json, arb::venues::bsc_dex::pools::{families, events, universe_wake_topics}.

use std::collections::HashSet;

use alloy_primitives::{B256, keccak256};
use serde_json::Value;

use arb::venues::bsc_dex::pools::{events, families, universe_wake_topics};

/// Темы обмена (канонические подписи событий).
fn swap_topics() -> HashSet<B256> {
    [
        "Swap(address,uint256,uint256,uint256,uint256,address)",
        "Sync(uint112,uint112)",
        "Sync(uint256,uint256)",
        "Swap(address,address,int256,int256,uint160,uint128,int24)",
        "Swap(address,address,int256,int256,uint160,uint128,int24,uint128,uint128)",
        "Swap(bytes32,address,int128,int128,uint160,uint128,int24,uint24)",
        "Swap(bytes32,address,int128,int128,uint160,uint128,int24,uint24,uint16)",
        "Swap(bytes32,address,int128,int128,uint24,uint24,uint16)",
        "Swap(bytes32,address,address,uint256,uint256)",
        "Swap(address,address,uint24,bytes32,bytes32,uint24,bytes32,bytes32)",
        "Swap(address,address,address,uint256,uint256,address)",
        "Swap(address,uint256,uint256,uint256,uint256,address,bool)",
        "LOG_SWAP(address,address,address,uint256,uint256)",
        "TokenPurchase(address,uint256,uint256)",
        "EthPurchase(address,uint256,uint256)",
        "TokenExchange(address,int128,uint256,int128,uint256)",
        "TokenExchangeUnderlying(address,int128,uint256,int128,uint256)",
        "TokenExchange(address,uint256,uint256,uint256,uint256)",
        "TokenExchange(address,uint256,uint256,uint256,uint256,uint256,uint256)",
        "DODOSwap(address,address,uint256,uint256,address,address)",
        "Conversion(address,address,address,uint256,uint256,int256)",
        "TokensTraded(bytes32,address,address,uint256,uint256,uint256,uint256,uint256,address)",
        "Transfer(address,address,uint256)",
    ]
    .iter()
    .map(|s| keccak256(s.as_bytes()))
    .collect()
}

/// Виды всех DEX из таблицы первого запуска: (id, вид). Паника — файл не по формату.
fn kinds() -> Vec<&'static families::Family> {
    let rows: Vec<Value> = serde_json::from_reader(std::fs::File::open("config/first_run_dex.json").unwrap()).unwrap();
    rows.iter()
        .filter_map(|r| {
            let kind = r["settings"]["dex.kind"].as_str()?;
            families::make(r["id"].as_str()?, kind)
        })
        .collect()
}

#[test]
fn no_wake_topic_is_a_swap_topic() {
    let swaps = swap_topics();
    let all = kinds();
    assert!(all.len() > 200, "видов в таблице: {}", all.len());
    let metric: HashSet<B256> = all
        .iter()
        .filter(|f| f.proto == families::Proto::MetricOmm)
        .flat_map(|f| events::liquidity_topics(f))
        .collect();
    for f in &all {
        let wake = universe_wake_topics::of(f);
        for t in &wake {
            assert!(!swaps.contains(t), "{} ({:?}): тема пробуждения {t} — тема обмена", f.id, f.proto);
            assert!(!metric.contains(t), "{}: тема пробуждения {t} — тема пула Metric", f.id);
        }
        if f.proto == families::Proto::MetricOmm {
            assert!(wake.is_empty(), "{}: у Metric пробуждения нет", f.id);
        }
    }
}

#[test]
fn swap_like_market_topics_are_replaced_by_liquidity_adds() {
    let mint = keccak256("Mint(address,uint256,uint256)");
    let mut seen = HashSet::new();
    for f in kinds() {
        let wake = universe_wake_topics::of(f);
        let market = events::liquidity_topics(f);
        match f.proto {
            families::Proto::Solidly | families::Proto::SolidlyV1 | families::Proto::AeroBasic => {
                assert_eq!(wake, vec![mint], "{}: Solidly — Mint пула", f.id);
                seen.insert("solidly");
            }
            _ if format!("{:?}", f.variant) == "BalancerV1" => {
                assert_eq!(wake, vec![keccak256("LOG_JOIN(address,address,uint256)")], "{}", f.id);
                seen.insert("balancer_v1");
            }
            _ if format!("{:?}", f.variant) == "UniswapV1" => {
                assert_eq!(wake, vec![keccak256("AddLiquidity(address,uint256,uint256)")], "{}", f.id);
                seen.insert("uniswap_v1");
            }
            families::Proto::V2 if format!("{:?}", f.variant) == "Base" => {
                assert_eq!(wake, vec![mint], "{}: V2 — Mint пары", f.id);
            }
            _ => {}
        }
        let excluded = ["BancorLegacy", "BancorV3", "MintClub", "RubiconClassic", "Carbon"];
        let v = format!("{:?}", f.variant);
        let dropped = f.proto == families::Proto::MetricOmm || excluded.contains(&v.as_str()) || v.starts_with("Umbrae");
        if !market.is_empty() && !dropped {
            assert!(!wake.is_empty(), "{} ({v}): темы ликвидности у рынка есть, пробуждения — нет", f.id);
        }
    }
    assert!(seen.contains("solidly") && seen.contains("balancer_v1") && seen.contains("uniswap_v1"), "{seen:?}");
}
