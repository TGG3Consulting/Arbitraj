//! Файл: tests/eth_modules_704_705.rs
//! Что проверяет: решения 704 (EtherVista) и 705 (Ring) — круги через них исполняются шагом BASIN принятого исполнителя и модулем,
//! который размещает бот. Запись — живые пары Ethereum, eth_simulateV1 с кодом сборок contracts/out/newfam и движка v6/v7
//! (tests/data/eth_modules_2026-12-27.json, scripts/record_eth_modules_1227.py):
//! - данные вызова бота побайтно равны записанным, полученное кошельком равно расчёту бота (Ring — обе стороны, EtherVista — обе
//!   стороны с платой ETH);
//! - минимум на единицу выше — откат; на модуле после сделок пусто, запас EtherVista прежний; без запаса продажа откатывается;
//! - виды с модулем имеют шаг исполнителя с v5, без модуля — нет.
//!
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex::{exec, pools, quote}. Моков нет.

mod route_common;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, B256, U256};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{EtherVistaState, PoolState, Side};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::chain::Step;
use arb::venues::bsc_dex::exec::executor::{abi::ArbExecutor, call, code::Version, entry};
use arb::venues::bsc_dex::exec::plan::Order;
use arb::venues::bsc_dex::pools::exec_kind::ExecKind;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::{ethervista_known, exec_callback, families};
use arb::venues::bsc_dex::quote::{pool_quote, route_calc::{self, Leg}, select::Usable};

const WETH: &str = "0xc02aaa39b223fe8d0a0e5c4f27ead9083c756cc2";

fn num(v: &Value) -> U256 {
    v.as_str().unwrap().parse().unwrap()
}

fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

fn record() -> Value {
    serde_json::from_str(include_str!("data/eth_modules_2026-12-27.json")).unwrap()
}

fn rows<'a>(rec: &'a Value, dex: &str) -> Vec<&'a Value> {
    rec["rows"].as_array().unwrap().iter().filter(|r| r["dex"] == dex).collect()
}

/// Окружение, где dex.router вида `kind` — модуль записи.
async fn ctx(kind: &str, module: &Value) -> Ctx {
    let c = route_common::ctx().await;
    c.settings.set("dex.deadline_s", Scope::Venue("bsc_dex".into()), Some(json!(60)), "тест").await.unwrap();
    c.settings.set("dex.router", Scope::Dex(kind.into()), Some(module.clone()), "тест").await.unwrap();
    c
}

/// Данные вызова исполнителя кошелька на один шаг.
fn calldata(ctx: &Ctx, e: &Entry, (token_in, token_out): (Address, Address), amount: U256) -> String {
    assert_eq!(entry::fits(ctx, e).unwrap().0, ExecKind::Basin);
    let order = Order { token_in, token_out, amount_in: amount, min_out: U256::ONE };
    let step = Step { entry: e.clone(), order, from_wallet: true, to_wallet: true };
    let c = call::build(ctx, &[vec![step]], Address::ZERO, 0).unwrap();
    let data = ArbExecutor::executeCall {
        tokenIn: token_in,
        amountIn: U256::ZERO,
        tokenOut: token_out,
        minOut: U256::ONE,
        deadline: U256::MAX,
        steps: c.steps,
    };
    format!("0x{}", alloy_primitives::hex::encode(data.abi_encode()))
}

/// Обмен записи `x` прошёл, его данные и полученное — как у бота.
fn same(ctx: &Ctx, e: &Entry, pair: (Address, Address), amount: U256, x: &Value) {
    let what = format!("{} {}", e.pool.family, x["received"]);
    assert_eq!(x["status"], "0x1", "{what}");
    assert_eq!(calldata(ctx, e, pair, amount), x["calldata"].as_str().unwrap(), "{what}");
    let quote = pool_quote::swap(ctx, e, pair.0, true, amount).unwrap_or_else(|err| panic!("{what}: {}", err.message));
    assert_eq!(quote.amount_out, num(&x["received"]), "{what}");
}

#[tokio::test]
async fn ring_pairs_trade_both_ways_through_the_module() {
    let rec = record();
    let ring: Value = serde_json::from_str(include_str!("data/first_run_dex_2026-11-26/ring_ethereum.json")).unwrap();
    let weth: Address = WETH.parse().unwrap();
    let list = rows(&rec, "ring-exchange-ethereum");
    assert_eq!(list.len(), 4);
    for r in list {
        let ctx = ctx("ring_few_v5", &r["module"]).await;
        let token = addr(&r["token"]);
        let wrapper = |a: Address| addr(&ring["wrappers"][format!("{a:#x}")]);
        // Стороны пары — в порядке адресов обёрток, а не исходных монет.
        let sides = if wrapper(weth) < wrapper(token) { (weth, token) } else { (token, weth) };
        let entry = |x: &Value| {
            let mut e = route_common::base("ring_few_v5", Some(3000), addr(&r["pool"]), token, weth);
            (e.pool.token0, e.pool.token1) = sides;
            e.pool.state = PoolState::V2 { reserve0: num(&x["reserves"][0]), reserve1: num(&x["reserves"][1]) };
            e
        };
        same(&ctx, &entry(&r["buy"]), (weth, token), num(&r["amount"]), &r["buy"]);
        same(&ctx, &entry(&r["sell"]), (token, weth), num(&r["sell"]["input"]), &r["sell"]);
        assert_eq!(r["above_minimum"]["status"], "0x0");
        assert_eq!((&r["left"]["weth"], &r["left"]["token"]), (&json!("0"), &json!("0")), "на модуле пусто");
    }
}

#[tokio::test]
async fn ethervista_pairs_trade_both_ways_with_the_eth_reserve() {
    let rec = record();
    let weth: Address = WETH.parse().unwrap();
    let mut both = 0;
    for r in rows(&rec, "ethervista") {
        let ctx = ctx("ethervista_v5", &r["module"]).await;
        let token = addr(&r["token"]);
        let entry = |x: &Value| {
            let mut e = route_common::base("ethervista_v5", None, addr(&r["pool"]), token, weth);
            let held = if e.pool.token0 == weth { ("held_weth", "held_token") } else { ("held_token", "held_weth") };
            e.pool.state = PoolState::EtherVista(Box::new(EtherVistaState {
                reserve0: num(&x["reserves"][0]),
                reserve1: num(&x["reserves"][1]),
                balance0: num(&x[held.0]),
                balance1: num(&x[held.1]),
                wrapped: weth,
                buy_fee: num(&r["fees"][0]),
                sell_fee: num(&r["fees"][1]),
            }));
            e
        };
        if r["buy"]["status"] != "0x1" {
            continue; // монета с налогом на перевод: пара её обмен откатывает
        }
        same(&ctx, &entry(&r["buy"]), (weth, token), num(&r["amount"]), &r["buy"]);
        assert_eq!(r["left"]["reserve"], r["reserve"], "запас после сделок прежний");
        assert_eq!((&r["left"]["weth"], &r["left"]["token"]), (&json!("0"), &json!("0")), "на модуле пусто");
        if r["sell"]["status"] != "0x1" {
            continue; // монета запрещает продажу через чужой контракт — такое направление закрывает проба пула
        }
        same(&ctx, &entry(&r["sell"]), (token, weth), num(&r["sell"]["input"]), &r["sell"]);
        assert_eq!(r["without_reserve"]["error"], "execution reverted: fee reserve");
        both += 1;
    }
    assert_eq!(both, 3);
}

/// Решение 707 (Г2): продажа, на чей сбор запаса модуля не хватает (или он ещё не прочитан), в маршрут не берётся; покупка — берётся.
#[tokio::test]
async fn a_sale_without_the_reserve_is_not_routed() {
    let rec = record();
    let weth: Address = WETH.parse().unwrap();
    let r = rows(&rec, "ethervista").into_iter().find(|r| r["left"]["reserve"] == r["reserve"] && r["sell"]["status"] == "0x1").unwrap();
    let ctx = ctx("ethervista_v5", &r["module"]).await;
    let (token, x) = (addr(&r["token"]), &r["sell"]);
    let mut e = route_common::base("ethervista_v5", None, addr(&r["pool"]), token, weth);
    let held = if e.pool.token0 == weth { ("held_weth", "held_token") } else { ("held_token", "held_weth") };
    let fee = num(&r["fees"][1]);
    e.pool.state = PoolState::EtherVista(Box::new(EtherVistaState {
        reserve0: num(&x["reserves"][0]),
        reserve1: num(&x["reserves"][1]),
        balance0: num(&x[held.0]),
        balance1: num(&x[held.1]),
        wrapped: weth,
        buy_fee: num(&r["fees"][0]),
        sell_fee: fee,
    }));
    let usable = || Usable { one_share_only: false, gas: 100_000, hook_pct: Decimal::ZERO, tax_pct: Decimal::ZERO, hook: Default::default() };
    let leg = |a: Address, b: Address| Leg { entry: e.clone(), usable: usable(), token_in: a, token_out: b, dec_in: 18, dec_out: 18 };
    let path = |a: Address, b: Address, units: U256| {
        let qty = Decimal::from_i128_with_scale(units.to::<u128>() as i128, 18);
        route_calc::eval(&ctx, &[leg(a, b)], Side::Sell, qty, Decimal::ONE).map(|p| p.hops[0].swapped.amount_out).map_err(|e| e.message)
    };
    let sale = || path(token, weth, num(&x["input"]));
    let short = |got: Result<U256, String>| got.is_err_and(|m| m.contains(ethervista_known::SHORT));
    assert!(short(sale()), "запас ещё не прочитан");
    let module = addr(&r["module"]);
    ethervista_known::set(&ctx, e.family, module, B256::ZERO, fee - U256::ONE);
    assert!(short(sale()), "на единицу меньше сбора");
    assert!(path(weth, token, num(&r["amount"])).is_ok(), "покупке запас не нужен");
    ethervista_known::set(&ctx, e.family, module, B256::ZERO, fee);
    assert_eq!(sale().unwrap(), num(&x["received"]));
}

#[test]
fn only_the_kinds_with_a_module_have_the_step() {
    for (before, after) in [("ethervista_native", "ethervista_v5"), ("ring_few_v2", "ring_few_v5")] {
        let (old, new) = (families::make(before, before).unwrap(), families::make(after, after).unwrap());
        assert_eq!((old.executor_kind, new.executor_kind), (None, Some(ExecKind::Basin)));
        assert_eq!((old.variant, old.graphable, old.tradable), (new.variant, new.graphable, new.tradable), "{after}: торговля без шага — прежняя");
    }
    assert!(exec_callback::step_absent(ExecKind::Basin, Version::V5).is_none());
    assert!(exec_callback::step_absent(ExecKind::Basin, Version::V4).is_some());
}
