//! Файл: tests/nocex_579_t6_record.rs
//! Что делает: решение 579, Т6 и Т5 — вселенная Ethereum без бирж на 46 парах Uniswap V2 одного блока, которые бот сам
//! прочитал через публичный узел (tests/data/nocex_579_t6_2026-12-24, блок 26700405), с настройками той же записи
//! (tests/data/rec579/scenario.json):
//! - цена пары бота равна ответу роутера Uniswap getAmountsOut на том же блоке, до единицы;
//! - отбор и перебор находят оба круга USDT длины 3 (через WETH и USDC), выход на 100 USDT — как у отдельного расчёта по
//!   формуле пары (python по тем же резервам): 99,258432 и 98,925242 — на этом блоке круг в убыток, сделки нет;
//! - Т5: DAI без пары с USDT при dex.route_max_hops = 1 — составная оценка через WETH.
//!
//! Условное: газ обмена и «сверка с квотером прошла» у трёх пулов круга; их налоги — нули (в записи пробы WETH и USDC
//! прошли, перевод USDT — 0). Чего нет: газа круга и цены обмена выручки — им нужен канал отправки, в записи он запрещён.
//! Кто вызывает: cargo test.
//! От чего зависит: tests/route_common, arb::venues::bsc_dex::{parts, tokens_universe, pools, quote}.

mod route_common;

use std::collections::{HashMap, HashSet};

use alloy_primitives::{Address, U256, address};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{PoolRef, PoolState, VenueId};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{graph, universe_select};
use arb::venues::bsc_dex::quote::bases_liquid::{Liquid, Via};
use arb::venues::bsc_dex::quote::cycle_rate::Rates;
use arb::venues::bsc_dex::quote::usd_path::Ladder;
use arb::venues::bsc_dex::quote::{cycle, cycle_rank, rate};
use arb::venues::bsc_dex::tokens_universe;
use route_common::{base, clean_taxes, ctx};

const USDT: Address = address!("0xdac17f958d2ee523a2206206994597c13d831ec7");
const WETH: Address = address!("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2");
const USDC: Address = address!("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48");
const DAI: Address = address!("0x6b175474e89094c44da98b954eedeac495271d0f");
const WETH_USDT: Address = address!("0x0d4a11d5eeaac28ec3f61d100daf4d40471f1852");
const USDC_WETH: Address = address!("0xb4e16d0168e52d35cacd2c6185b44281ec28c9dc");
const USDC_USDT: Address = address!("0x3041cbd36888becc7bbcbc0045e3b1f144466f5f");
const DAI_WETH: Address = address!("0xa478c2975ab1ea89e8196811f51a7b7ade33eb11");

fn read(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

fn units(v: &Value) -> U256 {
    v.as_str().unwrap().parse().unwrap()
}

/// Пара записи. Встречный токен — первый из USDT, WETH, USDC, DAI, что есть в паре (по нему глубина в USDT).
fn entry(rec: &Value, p: &Value) -> Entry {
    let (t0, t1) = (addr(&p["token0"]), addr(&p["token1"]));
    let counter = [USDT, WETH, USDC, DAI].into_iter().find(|t| [t0, t1].contains(t)).unwrap_or(t1);
    let coin = if counter == t0 { t1 } else { t0 };
    let mut e = base("uniswap_v2", Some(3000), addr(&p["pool"]), coin, counter);
    e.pool.venue = VenueId("eth_dex".into());
    e.pool.block = rec["block"].as_u64().unwrap();
    e.pool.state = PoolState::V2 { reserve0: units(&p["reserve0"]), reserve1: units(&p["reserve1"]) };
    e.ticker = rec["tokens"][format!("{coin:#x}")]["symbol"].as_str().unwrap().into();
    e
}

/// Площадка eth_dex без бирж: настройки сценария записи, во вселенной — пары записи. Ошибок нет (паника теста).
async fn scene() -> (Parts, Value) {
    let p = Parts::new(ctx().await.for_place("eth_dex"));
    for k in read("tests/data/rec579/scenario.json")["settings"].as_array().unwrap() {
        let scope = match k["scope"].as_str().unwrap() {
            "global" => Scope::Global,
            "venue" => Scope::Venue("eth_dex".into()),
            dex => Scope::Dex(dex.trim_start_matches("dex:").into()),
        };
        let name = k["name"].as_str().unwrap();
        p.ctx.settings.set(name, scope, Some(k["value"].clone()), "тест").await.unwrap_or_else(|e| panic!("{name}: {e}"));
    }
    let rec = read("tests/data/nocex_579_t6_2026-12-24/pools.json");
    let u = p.universe();
    u.tokens.sync(None, &tokens_universe::anchor(&p.ctx));
    for (t, v) in rec["tokens"].as_object().unwrap() {
        u.tokens.remember_decimals(t.parse().unwrap(), v["decimals"].as_u64().unwrap() as u8);
    }
    for x in rec["pools"].as_array().unwrap() {
        u.reg.put(entry(&rec, x));
    }
    for pool in [WETH_USDT, USDC_WETH, USDC_USDT] {
        u.checks.update_pool(&PoolRef::Contract(pool), |f| {
            f.gas_buy = Some(120_000);
            f.gas_sell = Some(120_000);
            f.quoter.buy = Some(Ok(()));
            f.quoter.sell = Some(Ok(()));
            f.taxes = Some(clean_taxes());
        });
    }
    (p, rec)
}

/// Выход пары Uniswap V2 (комиссия 0,3 %): резервы записи, вход `t` в количестве `x`.
fn out(rec: &Value, pool: Address, t: Address, x: U256) -> U256 {
    let p = rec["pools"].as_array().unwrap().iter().find(|p| addr(&p["pool"]) == pool).unwrap();
    let (r0, r1) = (units(&p["reserve0"]), units(&p["reserve1"]));
    let (i, o) = if addr(&p["token0"]) == t { (r0, r1) } else { (r1, r0) };
    let x = x * U256::from(997);
    x * o / (i * U256::from(1000) + x)
}

#[tokio::test]
async fn pair_price_equals_router_on_the_same_block() {
    let (p, rec) = scene().await;
    let pool = p.universe().reg.get(&PoolRef::Contract(WETH_USDT)).unwrap();
    let asks = rec["getAmountsOut"].as_array().unwrap();
    assert_eq!(asks.len(), 2);
    for a in asks {
        let (t, x, want) = (addr(&a["path"][0]), units(&a["amounts"][0]), units(&a["amounts"][1]));
        let got = rate::best_in(&p.ctx, std::slice::from_ref(&pool), WETH, t, x).unwrap();
        assert_eq!((got, out(&rec, WETH_USDT, t, x)), (want, want), "вход {t}");
    }
}

#[tokio::test]
async fn both_usdt_circles_are_found_and_priced() {
    let (p, _) = scene().await;
    let u = p.universe();
    let q = p.quoting_of(&u, false);
    let (pools, tokens) = universe_select::pick(&q).await.expect("отбор кругов");
    let want: HashSet<PoolRef> = [WETH_USDT, USDC_WETH, USDC_USDT].map(PoolRef::Contract).into();
    assert_eq!((pools, tokens), (want, HashSet::from([USDT, WETH, USDC])));
    let g = graph::build(&p.ctx, &u.reg, &u.tokens, 6).expect("граф вселенной");
    let mut rates = Rates::new(&g, u.reg.depth());
    let paths = cycle_rank::top(&p.ctx, &g, &mut rates, USDT, 3, 20, None).paths;
    let dec: HashMap<Address, u8> = [(USDT, 6), (USDC, 6), (WETH, 18)].into();
    let mut got: Vec<Decimal> = Vec::new();
    for path in &paths {
        let legs = cycle::legs_for_cycle(&q, path, 6, &dec).expect("ноги круга");
        got.push(cycle::eval(&p.ctx, &legs, Decimal::from(100)).expect("расчёт круга").usdt);
    }
    got.sort();
    assert_eq!(got, [Decimal::new(98_925_242, 6), Decimal::new(99_258_432, 6)]);
}

#[tokio::test]
async fn t5_dai_goes_to_usdt_through_weth() {
    let (p, rec) = scene().await;
    let (u, ctx) = (p.universe(), &p.ctx);
    ctx.settings.set("dex.route_max_hops", Scope::Venue("eth_dex".into()), Some(json!(1)), "тест").await.unwrap();
    let g = graph::build(ctx, &u.reg, &u.tokens, 6).expect("граф вселенной");
    let rates = Rates::new_split(&g, &u.reg);
    let lad = Ladder::new(ctx, &g, USDT).expect("лестница якоря");
    assert!(!lad.reaches(DAI) && lad.reaches(WETH));
    let liq = Liquid::new(ctx, &lad);
    assert_eq!(liq.via(ctx, &g, &lad, DAI), Via::Liquid(WETH));
    let dai = U256::from(50) * U256::from(10).pow(U256::from(18));
    let want = out(&rec, WETH_USDT, WETH, out(&rec, DAI_WETH, DAI, dai));
    assert_eq!(liq.to_anchor(ctx, (&g, &rates, &lad), (DAI, dai), true), Some((want, Via::Liquid(WETH))));
}
