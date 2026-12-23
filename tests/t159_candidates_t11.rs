//! Файл: tests/t159_candidates_t11.rs
//! Что проверяет: Т11 (t159 рев.1) — прямые верха прибыли стороны DEX на ЗАПИСАННЫХ с сервера пулах живых кандидатов
//! (все пулы кандидата на одном блоке N): котировки бота не лучше ни одной прямой (tests/upper_common). Считает сам
//! тест; с расчётом бота (candidate.json — другой блок и суммы владельца) не сверяется и в репозиторий его не кладут.
//! Биржевая сторона записью не снимается (raw.book_frames не включаем): полный расчёт против верха и перебор участков —
//! на стаканах tests/data (core_size_upper_602.rs, core_size_cover_602.rs).
//!
//! Формат — tests/data/t159_cands/<сеть>/<номер>/:
//! - pools.json — `raw`: [{to, data, block, response}], eth_call к Multicall3 aggregate3 (запрос серверу, п. 3в);
//!   берутся пулы V2 (getReserves) и V3 (slot0, liquidity, tickSpacing, fee, tickBitmap, ticks), прочие виды тест
//!   печатает и пропускает;
//! - input.json — вход без сумм: {"coin", "cash", "mids": […], "decimals": {адрес: число}, "sizes": ["…"],
//!   "v2_fee_pips": {пул: пипсы}}.
//!
//! Кто вызывает: cargo test -- --ignored (записи пока нет).
//! От чего зависит: tests/route_common (окружение), tests/upper_common.

mod route_common;
mod upper_common;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use alloy::sol;
use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256, hex};
use arb::core::types::{Asset, CheckState, CoinCheck, PoolState, Side, VenueId};
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::mids::Mid;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::ticks::{TickData, TickMap};
use chrono::Utc;
use rust_decimal::Decimal;
use serde_json::Value;
use upper_common::{Pair, check_side, zero};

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
type Answers = BTreeMap<Address, Vec<(Bytes, Bytes)>>;

fn json(path: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn bytes(v: &Value) -> Vec<u8> {
    hex::decode(v.as_str().or(v["result"].as_str()).expect("hex")).unwrap()
}

fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

/// Все вызовы пачек; блок у всех один.
fn answers(raw: &Value) -> Answers {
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
fn entry(like: &Entry, pool: Address, a: &[(Bytes, Bytes)], fee: Option<u32>) -> Option<Entry> {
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

/// Окружение кандидата. Возвращает: части, пару, объёмы и сколько пулов взято / пропущено.
async fn load(dir: &Path) -> (Parts, Pair, Vec<Decimal>, (usize, usize)) {
    let (raw, input) = (json(&dir.join("pools.json")), json(&dir.join("input.json")));
    let base = route_common::parts().await;
    let (v2, v3) = (
        base.registry
            .get(&arb::core::types::PoolRef::Contract(
                route_common::WBNB_USDT_V2,
            ))
            .unwrap(),
        base.registry
            .get(&arb::core::types::PoolRef::Contract(
                route_common::CAKE_USDT_UNI,
            ))
            .unwrap(),
    );
    let p = Parts::new(route_common::ctx().await);
    let dec: HashMap<Address, u8> = input["decimals"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| {
            (
                k.parse().unwrap(),
                u8::try_from(v.as_u64().unwrap()).unwrap(),
            )
        })
        .collect();
    for (t, n) in &dec {
        p.tokens.remember_decimals(*t, *n);
    }
    let (coin, cash) = (addr(&input["coin"]), addr(&input["cash"]));
    let asset = |t: &str, a| Asset {
        chain: None,
        ticker: t.into(),
        contract: Some(a),
    };
    p.tokens.set(&[asset("USDT", cash), asset("CAKE", coin)]);
    let mids: Vec<Mid> = input["mids"]
        .as_array()
        .unwrap()
        .iter()
        .enumerate()
        .map(|(i, m)| Mid {
            address: addr(m),
            ticker: format!("M{i}"),
        })
        .collect();
    let all = mids
        .iter()
        .map(|m| asset(&m.ticker, m.address))
        .chain([asset("CAKE", coin)]);
    for a in all {
        p.checks.set_coin(CoinCheck {
            venue: VenueId("bsc_dex".into()),
            asset: a,
            taxes: CheckState::Known(zero()),
            source: "тест".into(),
            checked_at: Some(Utc::now()),
            wait: None,
        });
    }
    p.mids.set(mids);
    let (mut took, mut left) = (0, 0);
    for (pool, a) in answers(&raw["raw"]) {
        let fee = input["v2_fee_pips"][pool.to_string()]
            .as_u64()
            .map(|x| x as u32);
        let like = if fee.is_some() { &v2 } else { &v3 };
        let Some(e) = entry(like, pool, &a, fee) else {
            left += 1;
            continue;
        };
        took += 1;
        let r = e.pool.reference.clone();
        p.registry.put(e);
        p.checks.update_pool(&r, |f| {
            (f.gas_buy, f.gas_sell) = (Some(120_000), Some(120_000));
            (f.quoter.buy, f.quoter.sell) = (Some(Ok(())), Some(Ok(())));
            f.taxes = Some(route_common::clean_taxes());
        });
    }
    let sizes = input["sizes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| upper_common::d(s.as_str().unwrap()))
        .collect();
    let pair = Pair {
        coin: (coin, dec[&coin]),
        cash: (cash, dec[&cash]),
    };
    (p, pair, sizes, (took, left))
}

#[tokio::test]
#[ignore = "нет записи: часть 2, п. 27"]
async fn recorded_candidates_quotes_never_beat_lines() {
    let mut n = 0;
    for net in std::fs::read_dir("tests/data/t159_cands").expect("запись сервера") {
        for dir in std::fs::read_dir(net.unwrap().path()).unwrap() {
            let dir = dir.unwrap().path();
            let (p, pair, sizes, pools) = load(&dir).await;
            for side in [Side::Sell, Side::Buy] {
                let (quotes, better, kinds) = check_side(&p, pair, side, &sizes).await;
                println!(
                    "{}: {side:?} пулы {pools:?} {kinds:?}, котировок {quotes}, теснее ρ {better}",
                    dir.display()
                );
                n += quotes;
            }
        }
    }
    assert!(n > 100, "котировок мало: {n}");
}
