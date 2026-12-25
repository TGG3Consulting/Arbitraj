//! Файл: tests/universe_money_669.rs
//! Что проверяет: решение 669 — деньги и курсы предотбора вселенной:
//! - запись Umbrae (Base): пул, деньги которого лежат в одной из двух монет с курсом, не мелкий, какая бы это ни была сторона
//!   (pools/universe_judge.rs); курс, посчитанный от другого курса, не надёжнее его — условные пулы cbBTC;
//! - запись Uniswap V2 (Ethereum): один пул WETH с ценой на треть ниже не занижает курс WETH (pools/universe_fresh.rs) — условная копия;
//! - запись Camelot V4: у монет спящих пулов не спрашивают ни decimals, ни имён (pools/universe_screen.rs);
//! - список токенов с указателем (tokens_list.rs): порядок, повторы и имена — как раньше; снимок не меняется.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/{route_common, universe_rate_common, universe_npm_common}.

mod route_common;
mod universe_npm_common;
mod universe_rate_common;

use std::collections::HashSet;

use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use arb::core::types::{Asset, PoolState};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::num::to_decimal;
use arb::venues::bsc_dex::pools::universe_screen::{Bal, Prices, judge};
use arb::venues::bsc_dex::pools::universe_store::UniPool;
use arb::venues::bsc_dex::pools::{universe_fresh, universe_import, universe_unrated, universe_wave2::Fails};
use arb::venues::bsc_dex::tokens::Tokens;
use universe_npm_common::{MC, USDC, cfg};
use universe_rate_common::{USDT, WETH, WETH_USDT, copy, scene};

const BASE_WETH: &str = "0x4200000000000000000000000000000000000006";
const BASE_USDC: &str = "0x833589fcd6edb6e08f4c7c32d4f71b54bda02913";
const BASE_CBBTC: &str = "0xcbb7c0000ab88b473b1f5afd9ef808440eed33bf";

fn read(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(format!("tests/data/{path}")).unwrap()).unwrap()
}

/// Пул и остатки в целых токенах (decimals прочих монет записи — 18).
fn pool(at: &str, tokens: [&str; 2], raw: [U256; 2]) -> (UniPool, Option<Bal>) {
    let dec = |t: &str| {
        if t == BASE_USDC {
            6
        } else if t == BASE_CBBTC {
            8
        } else {
            18
        }
    };
    let x = json!({ "family": "umbrae", "address": at, "token0": tokens[0], "token1": tokens[1], "source": "enum", "block": 1, "live": true });
    let b = [0, 1].map(|i| to_decimal(raw[i], dec(tokens[i])));
    (serde_json::from_value(x).unwrap(), Some((b[0], b[1])))
}

#[test]
fn money_on_either_side_keeps_the_pool_awake() {
    let d = read("v2_pair_reason_620/base.json");
    let raw = d["cases"][0]["answers"][0][0]["returnData"].as_str().unwrap();
    let word = |i: usize| U256::from_str_radix(&raw[2 + 64 * i..66 + 64 * i], 16).unwrap();
    let d2 = read("first_run_dex_2026-11-26/umbrae_base_directory.json");
    let markets = ["dlmm", "damm"].map(|k| d2["markets"][k].as_array().unwrap().clone()).concat();
    let list: Vec<_> = markets
        .iter()
        .map(|m| {
            let t = [0, 1].map(|i| m["tokens"][i].as_str().unwrap());
            let b = [0, 1].map(|i| m["balances"][i].as_str().unwrap().parse().unwrap());
            pool(m["pool"].as_str().unwrap(), t, b)
        })
        .collect();
    // 345 USD в WETH и 1 USDC; якорь — USDC, то есть деньги — в монете с менее надёжным курсом.
    let one_sided = "0x39460a";
    let prices = Prices::default();
    prices.anchor(BASE_USDC.parse().unwrap());
    let pair = pool(d["pair"].as_str().unwrap(), [BASE_WETH, BASE_USDC], [word(0), word(1)]);
    assert_eq!(judge(&prices, vec![pair], Decimal::TEN).on.len(), 1, "пара даёт курс WETH");
    let v = judge(&prices, list, Decimal::ONE_HUNDRED);
    assert_eq!((v.on.len(), v.weak.len(), v.unpriced.len()), (3, 13, 0));
    let usd = v.on.iter().find(|x| format!("{:#x}", x.0.address).starts_with(one_sided)).expect("пул с деньгами в WETH спит").1;
    assert!((usd - Decimal::from(346)).abs() < Decimal::ONE, "деньги пула {usd}");
}

#[test]
fn a_derived_price_is_no_surer_than_its_source() {
    let d = read("v2_pair_reason_620/base.json");
    let raw = d["cases"][0]["answers"][0][0]["returnData"].as_str().unwrap();
    let [weth, usdc] = [0, 1].map(|i| U256::from_str_radix(&raw[2 + 64 * i..66 + 64 * i], 16).unwrap());
    let prices = Prices::default();
    prices.anchor(BASE_USDC.parse().unwrap());
    // Курс WETH — от записанной пары. Условное: два пула cbBTC — вдесятеро больше WETH, чем в паре, и втрое больше USDC.
    let k = |x: U256, n: u64| x * U256::from(n);
    for (at, tokens, raw) in [
        (d["pair"].as_str().unwrap(), [BASE_WETH, BASE_USDC], [weth, usdc]),
        ("0x0000000000000000000000000000000000000001", [BASE_WETH, BASE_CBBTC], [k(weth, 10), weth]),
        ("0x0000000000000000000000000000000000000002", [BASE_USDC, BASE_CBBTC], [k(usdc, 3), weth]),
    ] {
        assert_eq!(judge(&prices, vec![pool(at, tokens, raw)], Decimal::TEN).on.len(), 1);
    }
    let want = to_decimal(k(usdc, 3), 6).unwrap() / to_decimal(weth, 8).unwrap();
    assert_eq!(prices.get(&BASE_CBBTC.parse().unwrap()), Some(want), "курс через WETH сочтён надёжнее курса от якоря");
}

#[tokio::test]
async fn one_crooked_pool_does_not_move_the_price() {
    let s = scene(false).await;
    let real = s.u.reg.get(&WETH_USDT).unwrap();
    let PoolState::V2 { reserve0, reserve1 } = real.pool.state else { panic!("не V2") };
    let fair = to_decimal(reserve1, 6).unwrap() / to_decimal(reserve0, 18).unwrap();
    // Копия вдвое мельче, WETH в ней на треть дешевле.
    let mut bad = copy(&real, 7, (1, 2));
    if let PoolState::V2 { reserve1, .. } = &mut bad.pool.state {
        *reserve1 = *reserve1 * U256::from(2) / U256::from(3);
    }
    s.u.reg.put(bad);
    s.u.prices.anchor(USDT);
    universe_fresh::renew(&s.p, &s.u).await;
    let got = s.u.prices.get(&WETH).expect("курс WETH не обновлён");
    assert!((got / fair - Decimal::ONE).abs() < Decimal::new(1, 2), "курс {got} вместо {fair}");
}

#[tokio::test]
async fn coins_of_sleeping_pools_are_not_asked_about() {
    let (p, _, _, seen) = universe_npm_common::stand(route_common::ctx().await).await;
    let (tx, mut rx) = mpsc::channel(64);
    let (u, mut fails) = (p.universe(), Fails::default());
    universe_import::run(&p.ctx, &u, &cfg(), 7, (&tx, &Notify::new()), &mut fails).await;
    drop(tx);
    let mut all = Vec::new();
    while let Some(part) = rx.recv().await {
        all.extend(part);
    }
    let anchor: Address = USDC.parse().unwrap();
    u.prices.anchor(anchor);
    universe_npm_common::set(&p, "dex.min_pool_liquidity_usd", Scope::Venue("bsc_dex".into()), json!(100)).await;
    seen.lock().unwrap().clear();
    let v = universe_unrated::rate(&p.ctx, &u, (MC.parse().unwrap(), 10), all).await.unwrap();
    assert!(!v.on.is_empty() && !v.sleepers.is_empty() && !v.unpriced.is_empty(), "запись не различает");
    let known: HashSet<Address> = v.on.iter().flat_map(|x| [x.0.token0, x.0.token1]).chain([anchor]).collect();
    for ask in seen.lock().unwrap().iter() {
        let (coin, data) = ask.split_once(':').unwrap();
        let about = data.starts_with("0x313ce567") || data.starts_with("0x95d89b41");
        assert!(!about || known.contains(&coin.parse::<Address>().unwrap()), "спрошено о монете спящего пула: {ask}");
    }
}

#[test]
fn token_list_keeps_order_repeats_and_names() {
    let at = |n: u8| Address::repeat_byte(n);
    let coin = |t: &str, n: u8| Asset { chain: None, ticker: t.into(), contract: Some(at(n)) };
    let bare = |n: u8| coin(&format!("{:#x}", at(n)), n);
    let t = Tokens::default();
    t.set(&[coin("USDT", 1), coin("A", 2), coin("USDT", 3), coin("другое имя", 2)]);
    let list = |t: &Tokens| t.all().into_iter().map(|x| (x.ticker, x.address)).collect::<Vec<_>>();
    assert_eq!(list(&t), [("USDT".into(), at(1)), ("A".into(), at(2)), ("USDT".into(), at(3))]);
    assert_eq!(t.by_ticker("USDT").unwrap().address, at(1), "по тикеру — первый по порядку");
    t.learn(&[bare(4), coin("B", 4), coin("подмена", 1), bare(5)]);
    assert_eq!(t.ticker_of(at(4)), Some(format!("{:#x}", at(4))), "из повторов действует первый");
    t.learn(&[coin("B", 4), coin("C", 6)]);
    let names = |t: &Tokens| (1..8).map(|n| t.ticker_of(at(n))).collect::<Vec<_>>();
    let want: Vec<Option<String>> = vec![
        Some("USDT".into()),
        Some("A".into()),
        Some("USDT".into()),
        Some("B".into()),
        Some(format!("{:#x}", at(5))),
        Some("C".into()),
        None,
    ];
    assert_eq!(names(&t), want);
    // Снимок: новая монета и новое имя в нём не видны, а в списке — видны; без снимка — то же.
    let old = t.pinned();
    t.learn(&[coin("D", 5), coin("E", 8)]);
    assert_eq!((names(&old), old.all().len()), (want, 6));
    assert_eq!([5, 8].map(|n| t.ticker_of(at(n))), [Some("D".into()), Some("E".into())]);
    drop(old);
    t.learn(&[coin("F", 9)]);
    assert_eq!((t.ticker_of(at(9)), t.all().len()), (Some("F".into()), 8));
    // Рынок впереди: его имя главное, прежние монеты вселенной остаются.
    let market = Tokens::default();
    market.set(&[coin("BNB", 7), coin("A2", 2)]);
    t.sync(Some(&market), &[]);
    assert_eq!(list(&t)[..3], [("BNB".into(), at(7)), ("A2".into(), at(2)), ("USDT".into(), at(1))]);
    for (ticker, a) in list(&t) {
        assert_eq!(t.ticker_of(a), Some(ticker), "указатель разошёлся со списком");
    }
}
