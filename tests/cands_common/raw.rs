//! Файл: tests/cands_common/raw.rs
//! Что делает: разбор ответов узла записи Т11 (pools.json.gz, поле calls: пул → данные вызова → ответ) в записи пулов V2 и V3.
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

/// Ответы по пулу: данные вызова → данные ответа.
pub type Answers = BTreeMap<Address, Vec<(Bytes, Bytes)>>;

/// Все вызовы записи.
pub fn answers(calls: &Value) -> Answers {
    let bytes = |s: &str| Bytes::from(hex::decode(s).expect("hex"));
    let pools = calls.as_object().expect("calls").iter();
    pools
        .map(|(pool, rows)| {
            let rows = rows.as_object().expect("вызовы пула").iter();
            let rows = rows.map(|(c, r)| (bytes(c), bytes(r.as_str().expect("ответ"))));
            (pool.parse().expect("адрес пула"), rows.collect())
        })
        .collect()
}

/// Ответ вызова C без аргументов.
fn one<C: SolCall>(a: &[(Bytes, Bytes)], call: &C) -> Option<C::Return> {
    let data = call.abi_encode();
    let hit = a.iter().find(|(c, _)| c[..] == data[..])?;
    C::abi_decode_returns(&hit.1).ok()
}

/// Запись реестра: V2 или V3; монета — `coin`, валюта сети — `usdt` (как у пулов бота: котировка ищет «монета —
/// промежуточная», «промежуточная — валюта»). None — другой вид или слово текущего тика не прочитано.
pub fn entry(
    like: &Entry,
    pool: Address,
    a: &[(Bytes, Bytes)],
    fee: Option<u32>,
    (coin, cash): (Address, Address),
) -> Option<Entry> {
    let mut e = like.clone();
    e.pool.reference = arb::core::types::PoolRef::Contract(pool);
    (e.pool.token0, e.pool.token1) = (one(a, &token0Call {})?, one(a, &token1Call {})?);
    let (t0, t1) = (e.pool.token0, e.pool.token1);
    let turned = t1 == coin || t0 == cash;
    (e.coin, e.usdt) = if turned { (t1, t0) } else { (t0, t1) };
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
    let map = TickMap {
        spacing,
        ticks: ticks.into(),
        words: (*words.iter().min()?, *words.iter().max()?),
    };
    let here = map.covers(s.tick.as_i32());
    e.ticks = Some(map);
    here.then_some(e)
}

/// Пул без ликвидности и без тиков в прочитанных словах: обмена не даст ни в одну сторону. Ошибок нет.
pub fn empty(e: &Entry) -> bool {
    matches!(e.pool.state, PoolState::V3 { liquidity: 0, .. })
        && e.ticks.as_ref().is_some_and(|t| t.ticks.is_empty())
}
