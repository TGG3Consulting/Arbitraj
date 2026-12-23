//! Файл: venues/bsc_dex/pools/factory_ask_name.rs
//! Что делает: имя вызова вопроса по паре (factory_ask.rs Q) для заметок прохода — вынесено из factory_ask.rs (правило
//! 200 строк, Н9 критики 585 ч. 4).
//! Кто вызывает: factory_calls.rs, universe_asks.rs (через Q::name).
//! От чего зависит: factory_ask.rs (Q).
//! Настройки: нет.

use super::factory_ask::Q;

impl Q {
    /// Имя вызова для заметок прохода. Ошибок нет.
    pub fn name(self) -> &'static str {
        match self {
            Q::MintClub{..} => "tokenBond",
            Q::UniswapV1{..} => "getExchange",
            Q::Rubicon(..) => "getBestOffer",
            Q::Lighter(_) => "getOrderBookFromTokenPair",
            Q::Mooniswap => "pools",
            Q::V2 => "getPair",
            Q::UmbraeBins => "getAllPairs(tokenA,tokenB)",
            Q::EulerSwap => "poolsByPair",
            Q::Stabull(_) => "getCurve(base,quote)",
            Q::Antfarm(_) => "getPair(tokenA,tokenB,fee)",
            Q::V3(_) => "getPool",
            Q::Solidly { v1: false, .. } => "getPool(stable)",
            Q::Solidly { v1: true, .. } => "getPair(stable)",
            Q::Algebra => "poolByPair",
            Q::Slipstream(_) => "getPool(tickSpacing)",
            Q::Dodo => "getDODOPoolBidirection",
            Q::PancakeStable { three: false } => "getPairInfo",
            Q::PancakeStable { three: true } => "getThreePoolPairInfo",
            Q::ListaStable => "getPairInfos",
            Q::Woo(_) => "state(base)",
            Q::BaiBai(..) => "quoteToken",
            Q::Lunar(..) => "Y",
            Q::Elfomo(..) => "getSupportedPairs",
            Q::Nabla(..) => "getRouterAssets",
            Q::Maverick(_) => "lookup(tokenA, tokenB)",
            Q::Dmm => "getPools",
            Q::Izi(_) => "pool(tokenX, tokenY, fee)",
            Q::CurveCrypto(_) => "find_pool_for_coins",
            Q::AeroBasic => "getPool(a, b)",
            Q::Lb => "getAllLBPairs",
        }
    }
}
