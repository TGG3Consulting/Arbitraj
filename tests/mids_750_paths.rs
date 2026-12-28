//! Файл: tests/mids_750_paths.rs
//! Что проверяет: решение 750 — перевёрнутая запись пула (монета сделки — встречный токен) в прочих видах пути:
//! - монеты с разным числом знаков (USDT 6 → WETH 18 → USDC 6; пары Uniswap V2 Ethereum, запись universe_rate_640): котировка и сборка
//!   одинаковы при обоих видах записи, покупка и продажа;
//! - путь из трёх пулов: налог последнего пула — в цене (раньше брался наименьший по другим пулам, 0), сборка считает так же;
//! - нативная монета BNB: путь, у пула её стороны которого газ обёртки не измерен, пропускается и не гасит всю котировку.
//!
//! Пулы CAKE — запись tests/route_common. Условное: налог 2 % в тесте трёх пулов, закрытые квотером пулы.
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex.

mod route_common;

use alloy_primitives::{Address, U256, address};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{Asset, CheckState, CoinCheck, PoolRef, PoolState, Quote, RouteHop, Side, TokenTaxes, VenueId};
use arb::gateway::errors::GatewayResult;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::check::state::PoolTaxes;
use arb::venues::bsc_dex::exec::live;
use arb::venues::bsc_dex::parts::Parts;
use arb::venues::bsc_dex::pools::mids::Mid;
use arb::venues::bsc_dex::quote::steps::Names;
use arb::venues::bsc_dex::quote::via::Via;
use arb::venues::bsc_dex::quote::{graph_route, native_gas};
use route_common::{BTCB_WBNB_PCS, CAKE, CAKE_BTCB_UNI, CAKE_USDT_PCS, CAKE_USDT_UNI, CAKE_WBNB_PCS, USDT, WBNB, WBNB_USDT_V2, clean_taxes};

fn zero() -> TokenTaxes {
    TokenTaxes { buy_pct: Decimal::ZERO, sell_pct: Decimal::ZERO, transfer_pct: Decimal::ZERO }
}

fn asset(ticker: &str, a: Address) -> Asset {
    Asset { chain: None, ticker: ticker.into(), contract: Some(a) }
}

/// Сделка сцены: монета (тикер, адрес, знаки), расчётная монета (адрес, знаки), сторона, количество.
struct Deal<'a>(&'a str, Address, u8, (Address, u8), Side, Decimal);

/// Котировка графа и та же сделка живой сборкой: (котировка, расчётной монеты у сборки каждой доли).
async fn both(p: &Parts, d: &Deal<'_>) -> GatewayResult<(Quote, Decimal)> {
    let (q, taxes) = (p.quoting(), zero());
    let v = Via { q: &q, coin: d.1, usdt: d.3.0, side: d.4, taxes: &taxes, coin_dec: d.2, usdt_dec: d.3.1 };
    let names = Names { usdt: (d.3.0, "USDT"), coin: (d.1, d.0), mids: &p.mids, gas: "BNB" };
    let got = graph_route::quote(&v, &names, &asset(d.0, d.1), d.5, U256::from(50_000_000u64)).await?;
    let mut cash = Decimal::ZERO;
    for l in &got.route.as_ref().unwrap().legs {
        cash += live::path(&v, &l.hops, d.5, false).await?.0.usdt;
    }
    Ok((got, cash))
}

fn pools(q: &Quote) -> Vec<Vec<PoolRef>> {
    q.route.as_ref().unwrap().legs.iter().map(|l| l.hops.iter().map(|h: &RouteHop| h.pool.clone()).collect()).collect()
}

fn checked(p: &Parts, ticker: &str, a: Address) {
    p.checks.set_coin(CoinCheck {
        venue: VenueId("bsc_dex".into()), asset: asset(ticker, a), taxes: CheckState::Known(zero()), source: "тест".into(),
        checked_at: None, wait: None,
    });
}

fn facts(p: &Parts, r: &PoolRef, taxes: PoolTaxes) {
    p.checks.update_pool(r, |f| {
        (f.gas_buy, f.gas_sell, f.taxes) = (Some(120_000), Some(120_000), Some(taxes));
        (f.quoter.buy, f.quoter.sell) = (Some(Ok(())), Some(Ok(())));
    });
}

async fn set(p: &Parts, name: &str, v: Value) {
    p.ctx.settings.set(name, Scope::Venue("bsc_dex".into()), Some(v), "тест").await.unwrap();
}

const TETHER: Address = address!("0xdac17f958d2ee523a2206206994597c13d831ec7");
const USDC: Address = address!("0xa0b86991c6218b36c1d19d4a2e9eb0ce3606eb48");
const WETH: Address = address!("0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2");
const WETH_USDT: Address = address!("0x0d4a11d5eeaac28ec3f61d100daf4d40471f1852");
const USDC_WETH: Address = address!("0xb4e16d0168e52d35cacd2c6185b44281ec28c9dc");

/// Пара записи universe_rate_640 монетой `coin`: адрес, № токенов, резервы.
fn pair(at: Address, coin: Address, counter: Address) -> arb::venues::bsc_dex::pools::registry::Entry {
    let text = std::fs::read_to_string("tests/data/universe_rate_640/pairs.txt").unwrap();
    let line = text.lines().find(|l| l.starts_with(&format!("{at:#x}")[2..])).expect("пара записи");
    let f: Vec<&str> = line.split(' ').collect();
    let mut e = route_common::base("pancakeswap_v2", Some(3000), at, coin, counter);
    e.pool.state = PoolState::V2 { reserve0: U256::from_str_radix(f[3], 16).unwrap(), reserve1: U256::from_str_radix(f[4], 16).unwrap() };
    e
}

#[tokio::test]
async fn different_decimals_give_the_same_trade_on_both_sides() {
    for (side, qty) in [(Side::Buy, 5_000), (Side::Sell, 5_000)] {
        let mut seen = Vec::new();
        for flipped in [true, false] {
            let p = Parts::new(route_common::ctx().await);
            p.tokens.set(&[asset("USDT", TETHER), asset("USDC", USDC)]);
            for (t, d) in [(TETHER, 6), (USDC, 6), (WETH, 18)] {
                p.tokens.remember_decimals(t, d);
            }
            p.mids.set(vec![Mid { address: WETH, ticker: "WETH".into() }, Mid { address: USDC, ticker: "USDC".into() }]);
            checked(&p, "WETH", WETH);
            checked(&p, "USDC", USDC);
            let (coin, counter) = if flipped { (WETH, USDC) } else { (USDC, WETH) };
            for e in [pair(WETH_USDT, WETH, TETHER), pair(USDC_WETH, coin, counter)] {
                let r = e.pool.reference.clone();
                p.registry.put(e);
                facts(&p, &r, clean_taxes());
            }
            rate_only(&p);
            let (q, cash) = both(&p, &Deal("USDC", USDC, 6, (TETHER, 6), side, Decimal::from(qty))).await.unwrap_or_else(|e| panic!("{side:?}, перевёрнута = {flipped}: {}", e.message));
            let want = if side == Side::Buy { [WETH_USDT, USDC_WETH] } else { [USDC_WETH, WETH_USDT] };
            assert_eq!(pools(&q), vec![want.map(PoolRef::Contract).to_vec()]);
            assert_eq!(cash, (q.avg_price * q.fillable_qty).round_dp(6), "сборка = котировка");
            seen.push((q.fillable_qty, cash, q.route.unwrap().legs));
        }
        assert_eq!(seen[0], seen[1], "{side:?}");
        assert!(seen[0].1 > Decimal::from(4_900) && seen[0].1 < Decimal::from(5_100), "{side:?}: {:?}", seen[0].1);
    }
}

/// Условное: пул «USDC — USDT» — только курс USDC для глубины перевёрнутой пары; в сделку не идёт: квотером не сверен.
fn rate_only(p: &Parts) {
    let at = address!("0x00000000000000000000000000000000000000c5");
    let mut e = route_common::base("pancakeswap_v2", Some(3000), at, USDC, TETHER);
    let r = U256::from(10u64).pow(U256::from(13u64));
    e.pool.state = PoolState::V2 { reserve0: r, reserve1: r };
    p.registry.put(e);
}

#[tokio::test]
async fn three_pools_price_the_tax_of_the_last_one() {
    let p = route_common::parts().await;
    route_common::mids_checked(&p);
    set(&p, "smart.max_splits", json!(1)).await;
    for a in [CAKE_USDT_PCS, CAKE_USDT_UNI, CAKE_WBNB_PCS] {
        p.checks.update_pool(&PoolRef::Contract(a), |f| f.quoter = Default::default());
    }
    // Пул CAKE — BTCB записи перевёрнут: монета записи — BTCB. Покупка CAKE идёт его стороной «продажа».
    let last = PoolRef::Contract(CAKE_BTCB_UNI);
    let deal = Deal("CAKE", CAKE, 18, (USDT, 18), Side::Buy, Decimal::ONE);
    let (clean, live) = both(&p, &deal).await.unwrap_or_else(|e| panic!("{}", e.message));
    assert_eq!(pools(&clean), vec![vec![PoolRef::Contract(WBNB_USDT_V2), PoolRef::Contract(BTCB_WBNB_PCS), last.clone()]]);
    assert!((live - clean.avg_price * clean.fillable_qty).abs() < Decimal::new(1, 12));
    p.checks.update_pool(&last, |f| f.taxes = Some(PoolTaxes { sell_pct: Some(Decimal::TWO), ..clean_taxes() }));
    let q = p.quoting();
    let taxes = zero();
    let v = Via { q: &q, coin: CAKE, usdt: USDT, side: Side::Buy, taxes: &taxes, coin_dec: 18, usdt_dec: 18 };
    let names = Names { usdt: (USDT, "USDT"), coin: (CAKE, "CAKE"), mids: &p.mids, gas: "BNB" };
    let taxed = graph_route::quote(&v, &names, &asset("CAKE", CAKE), deal.5, U256::from(50_000_000u64)).await.unwrap();
    assert_eq!(pools(&taxed), pools(&clean));
    // Монет с пула нужно в 1 / 0,98 больше.
    let more = taxed.avg_price / clean.avg_price * Decimal::new(98, 2);
    assert!(more >= Decimal::ONE && more < Decimal::new(102, 2), "налог 2 % не в цене: {more}");
    let r = taxed.route.unwrap();
    assert!(!r.executable && r.exec_note.unwrap_or_default().contains("решение 39"), "пул V3 с налогом — не в пути через промежуточную");
}

#[tokio::test]
async fn a_bnb_pool_without_wrap_gas_does_not_kill_the_quote() {
    let p = route_common::parts().await;
    p.mids.set(vec![Mid { address: CAKE, ticker: "CAKE".into() }]);
    for (n, v) in [("dex.native_ticker", json!("BNB")), ("dex.native_wrapped", json!(format!("{WBNB:#x}"))), ("smart.max_splits", json!(2))] {
        set(&p, n, v).await;
    }
    let asset = asset("BNB", WBNB);
    let wrap = |a: Address, g: Option<Result<(u64, u64), String>>| p.checks.update_pool(&PoolRef::Contract(a), |f| f.wrap_gas = g);
    wrap(WBNB_USDT_V2, Some(Ok((9_000, 8_000))));
    wrap(CAKE_WBNB_PCS, Some(Ok((9_000, 8_000))));
    let taxes = zero();
    for side in [Side::Buy, Side::Sell] {
        let q = p.quoting();
        let v = Via { q: &q, coin: WBNB, usdt: USDT, side, taxes: &taxes, coin_dec: 18, usdt_dec: 18 };
        let names = Names { usdt: (USDT, "USDT"), coin: (WBNB, "BNB"), mids: &p.mids, gas: "BNB" };
        let quote = async || graph_route::quote(&v, &names, &asset, Decimal::from(1_000), U256::from(50_000_000u64)).await.unwrap();
        wrap(CAKE_WBNB_PCS, Some(Ok((9_000, 8_000))));
        let with = pools(&quote().await);
        assert!(with.iter().any(|l| l.contains(&PoolRef::Contract(CAKE_WBNB_PCS))), "{side:?}: путь через CAKE выгоден: {with:?}");
        for g in [None, Some(Err("проба обёртки не прошла".to_string()))] {
            wrap(CAKE_WBNB_PCS, g);
            let left = quote().await;
            assert_eq!(pools(&left), vec![vec![PoolRef::Contract(WBNB_USDT_V2)]], "{side:?}");
            native_gas::cost(&q, &left, U256::from(50_000_000u64)).unwrap_or_else(|e| panic!("{side:?}: {}", e.message)).expect("газ обёртки");
        }
    }
}
