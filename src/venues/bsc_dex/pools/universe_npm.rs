//! Файл: venues/bsc_dex/pools/universe_npm.rs
//! Что делает: решение 616, п. 7 — формы менеджеров позиций (NFT ликвидности с номером подряд): по номеру позиции — пул.
//! Так старые пулы видов без перечисления находятся по состоянию своего узла, без логов. Вызовы и разбор ответов (чистые
//! функции); обход — universe_import.rs. Формы:
//! - V3 (Uniswap, PancakeSwap и форки): positions(id) → токены, комиссия, ликвидность; пул — getPool фабрики;
//! - Algebra: positions(id) → токены (и деплоер, если слов ответа 12), ликвидность; пул — poolByPair / customPoolByPair;
//! - V4 (Uniswap): getPositionLiquidity(id), у живых positionInfo(id) — первые 25 байт PoolId, poolKeys — ключ пула;
//! - InfCl (PancakeSwap Infinity CL): то же, ключ — с менеджером и параметрами.
//!
//! Берутся позиции с ликвидностью > 0: пул без единой живой позиции пуст. Ключ V4 / Infinity сверяется: keccak ключа
//! начинается с тех же 25 байт. Сожжённый номер — откат или нули (пропуск).
//! Источники: Uniswap/v3-periphery NonfungiblePositionManager.sol (positions), Uniswap/v4-periphery PositionManager.sol и
//! libraries/PositionInfoLibrary.sol (poolId — старшие 200 бит), cryptoalgebra/Algebra periphery
//! NonfungiblePositionManager.sol, pancakeswap/infinity-periphery CLPositionManager.sol. Записи ответов —
//! tests/data/universe_npm_2026-12-24.
//! Кто вызывает: pools/universe_import.rs, tests/universe_npm_616.rs.
//! От чего зависит: pools/{abi_check, abi_v2v3, abi_algebra, abi_algebra_integral, families, key}.rs.
//! Настройки: нет.

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, Bytes, FixedBytes, U256};

use super::abi_algebra::IAlgebraFactory;
use super::abi_algebra_integral::IAlgebraIntegralFactory;
use super::abi_check::IPositionManagerKeys;
use super::abi_v2v3::IV3Factory;
use super::families::{Family, Proto};
use super::key::{InfinityPoolKeyData, PoolKey, UniswapPoolKeyData};
use super::universe_enum::Answer;

alloy::sol! {
    interface INpm {
        function factory() external view returns (address);
        function poolManager() external view returns (address);
        function clPoolManager() external view returns (address);
        function totalSupply() external view returns (uint256);
        function tokenByIndex(uint256 index) external view returns (uint256);
        function nextTokenId() external view returns (uint256);
        function positions(uint256 tokenId) external view;
        function getPositionLiquidity(uint256 tokenId) external view returns (uint128);
        function positionInfo(uint256 tokenId) external view returns (uint256);
    }
    interface ICLPositionKeys {
        function poolKeys(bytes25 poolId) external view returns (address currency0, address currency1, address hooks, address poolManager, uint24 fee, bytes32 parameters);
    }
}

/// Форма менеджера позиций вида.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Form {
    V3,
    Algebra,
    V4,
    InfCl,
}

/// Пул позиции до вопроса адреса: пара фабрики (комиссия V3 или деплоер Algebra) либо первые 25 байт PoolId.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Key {
    V3(Address, Address, u32),
    Algebra(Address, Address, Address),
    Id(FixedBytes<25>),
}

/// Форма вида DEX; None — менеджера позиций у вида нет или его пулы ищутся иначе. Ошибок нет.
pub fn form(f: &Family) -> Option<Form> {
    match f.proto {
        Proto::PancakeV3 | Proto::UniswapV3 => Some(Form::V3),
        Proto::Algebra | Proto::AlgebraIntegral | Proto::AlgebraDirFee => Some(Form::Algebra),
        Proto::UniswapV4 if super::v4_native::applies(f) => Some(Form::V4),
        Proto::InfinityCl if !f.variant.flux_native() => Some(Form::InfCl),
        _ => None,
    }
}

impl Form {
    /// Номера — у V4 / Infinity счётчик nextTokenId, у V3 / Algebra — перечисление ERC-721. Ошибок нет.
    pub fn by_id(self) -> bool {
        matches!(self, Form::V4 | Form::InfCl)
    }

    /// Настройка DEX, с которой сверяется менеджер, и вызов «чей ты». Ошибок нет.
    pub fn owner(self) -> (&'static str, Bytes) {
        match self {
            Form::V3 | Form::Algebra => ("dex.factory", INpm::factoryCall {}.abi_encode().into()),
            Form::V4 => ("dex.pool_manager", INpm::poolManagerCall {}.abi_encode().into()),
            Form::InfCl => ("dex.pool_manager", INpm::clPoolManagerCall {}.abi_encode().into()),
        }
    }

    /// Первый вопрос по номеру: у V3 / Algebra — позиция целиком, у V4 / Infinity — её ликвидность. Ошибок нет.
    pub fn first(self, id: u64) -> Bytes {
        let t = U256::from(id);
        Bytes::from(if self.by_id() {
            INpm::getPositionLiquidityCall { tokenId: t }.abi_encode()
        } else {
            INpm::positionsCall { tokenId: t }.abi_encode()
        })
    }

    /// Пул позиции V3 / Algebra по ответу positions; None — сожжена, пуста или ответ не той формы. Ошибок нет.
    pub fn position(self, a: &Answer) -> Option<Key> {
        let b = a.as_ref().ok()?;
        let word = |i: usize| b.get(i * 32..(i + 1) * 32).map(U256::from_be_slice);
        let addr = |i| word(i).map(|w| Address::from_word(B256::from(w)));
        let words = b.len() / 32;
        let deployer = self == Form::Algebra && words == 12;
        let liquidity = word(if self == Form::V3 || deployer { 7 } else { 6 })?;
        if liquidity.is_zero() || !matches!((self, words), (Form::V3, 12) | (Form::Algebra, 11 | 12)) {
            return None;
        }
        let (x, y) = (addr(2)?, addr(3)?);
        Some(match self {
            Form::V3 => Key::V3(x, y, word(4)?.saturating_to()),
            _ => Key::Algebra(x, y, if deployer { addr(4)? } else { Address::ZERO }),
        })
    }
}

/// Живая ли позиция V4 / Infinity: ликвидность > 0. Ошибок нет.
pub fn alive(a: &Answer) -> bool {
    let n = a.as_ref().ok().and_then(|b| INpm::getPositionLiquidityCall::abi_decode_returns(b).ok());
    n.is_some_and(|n| n > 0)
}

/// Вопрос positionInfo и его ответ — первые 25 байт PoolId; нули — позиции нет. Ошибок нет.
pub fn info(id: u64) -> Bytes {
    INpm::positionInfoCall { tokenId: U256::from(id) }.abi_encode().into()
}

pub fn info_key(a: &Answer) -> Option<Key> {
    let w = INpm::positionInfoCall::abi_decode_returns(a.as_ref().ok()?).ok()?;
    let short = FixedBytes::<25>::from_slice(&w.to_be_bytes::<32>()[..25]);
    (!short.is_zero()).then_some(Key::Id(short))
}

/// Вопрос адреса или ключа пула: к фабрике `owner` (V3, Algebra) или к менеджеру позиций `npm` (V4, Infinity). Ошибок нет.
pub fn ask(k: &Key, owner: Address, npm: Address) -> (Address, Bytes) {
    match *k {
        Key::V3(a, b, fee) => {
            let fee = alloy_primitives::aliases::U24::saturating_from(fee);
            (owner, IV3Factory::getPoolCall { tokenA: a, tokenB: b, fee }.abi_encode().into())
        }
        Key::Algebra(a, b, d) if d.is_zero() => (owner, IAlgebraFactory::poolByPairCall { tokenA: a, tokenB: b }.abi_encode().into()),
        Key::Algebra(a, b, d) => {
            let q = IAlgebraIntegralFactory::customPoolByPairCall { customDeployer: d, tokenA: a, tokenB: b };
            (owner, q.abi_encode().into())
        }
        Key::Id(short) => (npm, IPositionManagerKeys::poolKeysCall { poolId: short }.abi_encode().into()),
    }
}

/// Пул по ответу `ask`: (адрес пула или менеджера `owner`, PoolId у V4 / Infinity, токены пары). None — пула нет, ключ
/// чужого менеджера или не сходится с PoolId. Ошибок нет.
pub fn pool(form: Form, k: &Key, owner: Address, a: &Answer) -> Option<(Address, Option<B256>, Address, Address)> {
    let b = a.as_ref().ok()?;
    let (x, y, key) = match (k, form) {
        (Key::V3(x, y, _) | Key::Algebra(x, y, _), _) => {
            let at = super::universe_enum::decode_addr(a).filter(|p| !p.is_zero())?;
            return Some((at, None, *x, *y));
        }
        (Key::Id(_), Form::InfCl) => {
            let r = ICLPositionKeys::poolKeysCall::abi_decode_returns(b).ok().filter(|r| r.poolManager == owner)?;
            let key = InfinityPoolKeyData {
                currency0: r.currency0,
                currency1: r.currency1,
                hooks: r.hooks,
                manager: r.poolManager,
                fee: r.fee.to(),
                parameters: r.parameters,
            };
            (r.currency0, r.currency1, PoolKey::Infinity(key))
        }
        (Key::Id(_), _) => {
            let r = IPositionManagerKeys::poolKeysCall::abi_decode_returns(b).ok()?;
            let key = UniswapPoolKeyData {
                currency0: r.currency0,
                currency1: r.currency1,
                fee: r.fee.to(),
                tick_spacing: r.tickSpacing,
                hooks: r.hooks,
            };
            (r.currency0, r.currency1, PoolKey::Uniswap(key))
        }
    };
    let id = key.id();
    let same = matches!(k, Key::Id(short) if id[..25] == short[..]);
    same.then_some((owner, Some(id), x, y))
}
