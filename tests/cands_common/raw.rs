//! Файл: tests/cands_common/raw.rs
//! Что делает: разбор пачек Multicall3 aggregate3 записи Т11 (pools.json, поле raw) в записи пулов V2 и V3.
//! Кто вызывает: tests/cands_common/mod.rs.
//! От чего зависит: alloy (ABI), arb::venues::bsc_dex::pools.

use std::collections::BTreeMap;

use alloy::sol;
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256, hex};
use arb::core::types::PoolState;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::ticks::{TickData, TickMap};
use serde_json::Value;

sol! {
    struct Call3 { address target; bool allowFailure; bytes callData; }
    struct Result3 { bool success; bytes returnData; }
    function aggregate3(Call3[] calldata calls) external payable returns (Result3[] memory returnData);
    function token0() external view returns (address);
    function token1() external view returns (address);
    function getReserves() external view returns (uint112 a, uint112 b, uint32 t);
    function slot0() external view returns (uint160 sqrtPriceX96, int24 tick);
    function liquidity() external view returns (uint128);
    function tickSpacing() external view returns (int24);
    function fee() external view returns (uint24);
    function tickBitmap(int16 word) external view returns (uint256);
    function ticks(int24 tick) external view returns (uint128 gross, int128 net);
}

/// Ответы по пулу: данные вызова → данные ответа (успешные).
pub type Answers = BTreeMap<Address, Vec<(Bytes, Bytes)>>;

fn bytes(v: &Value) -> Vec<u8> {
    hex::decode(v.as_str().or(v["result"].as_str()).expect("hex")).unwrap()
}

/// Все вызовы пачек; блок у всех один.
pub fn answers(raw: &Value) -> Answers {
    let mut out = Answers::new();
    let mut blocks: Vec<String> = Vec::new();
    for r in raw.as_array().expect("raw") {
        blocks.push(r["block"].to_string());
        let calls = aggregate3Call::abi_decode(&bytes(&r["data"])).expect("aggregate3");
        let got = aggregate3Call::abi_decode_returns(&bytes(&r["response"])).expect("ответ");
        for (c, a) in calls.calls.iter().zip(got) {
            if a.success {
                out.entry(c.target)
                    .or_default()
                    .push((c.callData.clone(), a.returnData));
            }
        }
    }
    blocks.dedup();
    assert_eq!(blocks.len(), 1, "пулы на разных блоках: {blocks:?}");
    out
}

/// Ответ вызова C без аргументов.
fn one<C: SolCall>(a: &[(Bytes, Bytes)], call: &C) -> Option<C::Return> {
    let data = call.abi_encode();
    let hit = a.iter().find(|(c, _)| c[..] == data[..])?;
    C::abi_decode_returns(&hit.1).ok()
}

/// Запись реестра: V2 или V3; None — другой вид или пул прочитан не весь.
pub fn entry(like: &Entry, pool: Address, a: &[(Bytes, Bytes)], fee: Option<u32>) -> Option<Entry> {
    let mut e = like.clone();
    e.pool.reference = arb::core::types::PoolRef::Contract(pool);
    (e.pool.token0, e.pool.token1) = (one(a, &token0Call {})?, one(a, &token1Call {})?);
    (e.coin, e.usdt) = (e.pool.token0, e.pool.token1);
    if let Some(r) = one(a, &getReservesCall {}) {
        e.pool.fee_pips = Some(fee?);
        e.pool.state = PoolState::V2 {
            reserve0: U256::from(r.a),
            reserve1: U256::from(r.b),
        };
        return Some(e);
    }
    let s = one(a, &slot0Call {})?;
    e.pool.fee_pips = Some(one(a, &feeCall {})?.to());
    let spacing = one(a, &tickSpacingCall {})?.as_i32();
    e.pool.tick_spacing = Some(spacing);
    e.pool.state = PoolState::V3 {
        sqrt_price_x96: s.sqrtPriceX96.to(),
        liquidity: one(a, &liquidityCall {})?,
        tick: s.tick.as_i32(),
    };
    let words: Vec<i16> = a
        .iter()
        .filter_map(|(c, _)| Some(tickBitmapCall::abi_decode(c).ok()?.word))
        .collect();
    let mut ticks = BTreeMap::new();
    for (c, r) in a {
        if let (Ok(t), Ok(v)) = (ticksCall::abi_decode(c), ticksCall::abi_decode_returns(r)) {
            let data = TickData {
                gross: v.gross,
                net: v.net,
            };
            ticks.insert(t.tick.as_i32(), data);
        }
    }
    e.ticks = Some(TickMap {
        spacing,
        ticks: ticks.into(),
        words: (*words.iter().min()?, *words.iter().max()?),
    });
    Some(e)
}
