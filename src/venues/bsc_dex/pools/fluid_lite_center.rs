//! Файл: venues/bsc_dex/pools/fluid_lite_center.rs
//! Что делает: решение 581 (этап 2, Fluid DEX Lite) — внешняя цена центра пары на блоке `at`:
//! - DEPLOYER_CONTRACT — неизменяемое ядра, читается из его кода (eth_getCode того же блока): сборка ядра сверяется
//!   побайтно — код с обнулёнными словами неизменяемых (LIQUIDITY 494; DEPLOYER_CONTRACT 9337, 12742) даёт keccak
//!   deployedBytecode сборки deployments/mainnet/FluidDexLite.json (fluid-contracts-public@404d73f); оба слова DEPLOYER
//!   равны; иная сборка — внешней цены нет (лесенка);
//! - адрес контракта цены — AddressCalcs.addressCalc(DEPLOYER_CONTRACT, nonce) (libraries/addressCalcs.sol: адрес CREATE
//!   по RLP [deployer, nonce]; nonce 0 — адрес 0), nonce — биты 63..81 _dexVariables (core/helpers.sol:280, :230);
//! - цена — centerPrice(token0, token1) этого адреса тем же eth_call на `at` (helpers.sol:288, :231).
//!
//! Читается только у пар с nonce ≠ 0 (статическая внешняя цена или активный сдвиг центра); отказ — None (лесенка).
//! Кто вызывает: pools/fluid_lite_proof.rs (slots, filled).
//! От чего зависит: pools/balancer_v1.rs (data, views), node/rpc.rs, math/fluid_lite_prices.rs (bits),
//! core/types/fluid_dex_lite.rs.
//! Настройки: dex.multicall3 (вызов цены).

use alloy_primitives::{Address, B256, Bytes, U256, b256, keccak256};
use serde_json::{Value, json};

use crate::core::types::fluid_dex_lite::{Market, State};

use super::super::ctx::Ctx;
use super::super::math::fluid_lite_prices::bits;
use super::super::node::{call, rpc};
use super::balancer_v1::{data, views};
use super::order_read::Ask;

alloy::sol! {
    interface ICenterPrice {
        function centerPrice(address token0, address token1) external returns (uint256);
    }
}

/// keccak deployedBytecode сборки ядра (неизменяемые — нули).
const BUILD: B256 = b256!("c3860924be5788f8d089b713dab7f1d8638d65d36e0b500cbf28151c865b771a");
/// Смещения слов неизменяемых в коде этой сборки: LIQUIDITY.
const LIQUIDITY_AT: [usize; 1] = [494];
/// Смещения слов DEPLOYER_CONTRACT.
const DEPLOYER_AT: [usize; 2] = [9337, 12742];

/// DEPLOYER_CONTRACT из кода ядра (см. шапку). None — иная сборка. Ошибок нет.
pub fn deployer(code: &[u8]) -> Option<Address> {
    let words = || LIQUIDITY_AT.iter().chain(&DEPLOYER_AT);
    if words().any(|&at| at + 32 > code.len()) {
        return None;
    }
    let mut zero = code.to_vec();
    words().for_each(|&at| zero[at..at + 32].fill(0));
    let d = &code[DEPLOYER_AT[0]..DEPLOYER_AT[0] + 32];
    (keccak256(&zero) == BUILD && d[..12] == [0; 12] && &code[DEPLOYER_AT[1]..DEPLOYER_AT[1] + 32] == d)
        .then(|| Address::from_slice(&d[12..]))
}

/// AddressCalcs.addressCalc(deployer, nonce): адрес CREATE. None — nonce 0 (контракт даёт адрес 0). Ошибок нет.
pub fn address_calc(deployer: Address, nonce: u32) -> Option<Address> {
    let mut rlp = Vec::with_capacity(27);
    let be = nonce.to_be_bytes();
    let tail: &[u8] = match nonce {
        0 => return None,
        1..=0xff => &be[3..],
        0x100..=0xffff => &be[2..],
        0x1_0000..=0xff_ffff => &be[1..],
        _ => &be[..],
    };
    let short = nonce <= 0x7f;
    let len = 21 + tail.len() + usize::from(!short);
    rlp.push(0xc0 + len as u8);
    rlp.push(0x94);
    rlp.extend_from_slice(deployer.as_slice());
    if !short {
        rlp.push(0x80 + tail.len() as u8);
    }
    rlp.extend_from_slice(tail);
    Some(Address::from_slice(&keccak256(&rlp)[12..]))
}

/// nonce контракта цены из _dexVariables (биты 63..81). Ошибок нет.
pub fn nonce(dex_variables: U256) -> u32 {
    bits(dex_variables, 63, 19).to::<u32>()
}

/// Вызов цены центра пары у контракта `target`.
pub(super) fn price_call(target: Address, m: Market) -> Ask {
    data(target, ICenterPrice::centerPriceCall { token0: m.token0, token1: m.token1 })
}

/// Цена центра из ответа price_call. None — не по ABI. Ошибок нет.
pub(super) fn price(raw: &Bytes) -> Option<U256> {
    call::decode::<ICenterPrice::centerPriceCall>(raw).ok()
}

/// Внешняя цена центра на `at` и её контракт; None — nonce 0, иная сборка ядра, отказ узла или ABI. Ошибок нет.
pub(super) async fn external(c: &Ctx, s: &State, dex_variables: U256, at: &Value) -> Option<(Address, U256)> {
    let n = nonce(dex_variables);
    if n == 0 {
        return None;
    }
    let code: Bytes = rpc::call(c, "eth_getCode", json!([s.dex, at])).await.ok()?;
    let target = address_calc(deployer(&code)?, n)?;
    let r = views(c, &[price_call(target, s.market)], at).await.ok()?;
    Some((target, price(r.first()?)?))
}
