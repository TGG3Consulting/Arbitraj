//! Файл: tests/deltaswap_step_699.rs
//! Что проверяет: решение 699 — круги через DeltaSwap исполняются шагом V2 принятого исполнителя:
//! - живые пары Ethereum, Base и Arbitrum (tests/data/deltaswap_step_*2026-12-27.json, eth_simulateV1, код движка v6/v7): данные вызова бота побайтно
//!   равны записанным, обмен прошёл, выход равен расчёту бота; на пипс меньше ставки пары — откат «K»;
//! - пара с порогом (запись Base): ставка шага — та, которую взяла пара (0 или 0,3 %), и у шага внутри доли — по его сумме;
//! - круг с парой DeltaSwap получает форму «исполнитель».
//!
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex::{exec, pools, quote}. Моков нет.

mod route_common;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::{Value, json};

use arb::core::types::{PoolState, pool::DeltaFee};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::ctx::Ctx;
use arb::venues::bsc_dex::exec::chain::Step;
use arb::venues::bsc_dex::exec::cycle_gate::{self, Form};
use arb::venues::bsc_dex::exec::executor::{abi::ArbExecutor, call, delta_fee};
use arb::venues::bsc_dex::exec::plan::Order;
use arb::venues::bsc_dex::pools::exec_kind::ExecKind;
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::quote::{pool_quote, route_calc::Leg, select::Usable};

const KIND: &str = "v2_deltaswap_router";
const EXECUTOR: &str = "0x00000000000000000000000000000000000000ee";

fn num(v: &Value) -> U256 {
    v.as_str().unwrap().parse().unwrap()
}

fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

/// Пара записи с её состоянием на блоке сделки.
fn entry(pool: Address, (token_in, token_out): (Address, Address), reserves: &Value, block: u64, x: &Value, fees: &Value) -> Entry {
    let mut e = route_common::base(KIND, None, pool, token_in, token_out);
    let (l, t) = (&x["liquidity_ema"], &x["trade_ema"]);
    e.pool.state = PoolState::DeltaSwap {
        reserve0: num(&reserves[0]),
        reserve1: num(&reserves[1]),
        fee: Box::new(DeltaFee {
            router: Address::ZERO,
            generation: 1,
            block,
            liquidity: num(&l[0]),
            liquidity_block: num(&l[1]).to(),
            traded: num(&t[0]),
            sum: num(&t[1]),
            trade_block: num(&t[2]).to(),
            rate: u8::try_from(fees[0].as_u64().unwrap()).unwrap(),
            threshold: u8::try_from(fees[1].as_u64().unwrap()).unwrap(),
        }),
    };
    e
}

fn step(e: &Entry, token_in: Address, token_out: Address, amount_in: U256, first: bool, last: bool) -> Step {
    let order = Order { token_in, token_out, amount_in, min_out: U256::ONE };
    Step { entry: e.clone(), order, from_wallet: first, to_wallet: last }
}

async fn ctx() -> Ctx {
    let c = route_common::ctx().await;
    c.settings.set("dex.deadline_s", Scope::Venue("bsc_dex".into()), Some(json!(60)), "тест").await.unwrap();
    c
}

/// Ставка в данных единственного шага вызова (uint32, V2 = вид 0).
fn pips(s: &ArbExecutor::Step) -> U256 {
    assert_eq!((s.kind, s.data.len()), (0, 32));
    U256::from_be_slice(&s.data)
}

#[tokio::test]
async fn live_pairs_take_the_accepted_v2_step() {
    let ctx = ctx().await;
    // Решение 707 (Г1): Base и Arbitrum — порог ставки и там 0. Отказ одной пары Arbitrum — запрет перевода самой монеты.
    for (text, chain, dead) in [
        (include_str!("data/deltaswap_step_2026-12-27.json"), 1, 0),
        (include_str!("data/deltaswap_step_base_2026-12-27.json"), 8453, 0),
        (include_str!("data/deltaswap_step_arbitrum_2026-12-27.json"), 42161, 2),
    ] {
        let rec: Value = serde_json::from_str(text).unwrap();
        assert_eq!(rec["chain_id"], chain);
        assert_eq!(live(&ctx, &rec), dead, "{chain}: пар без перевода монеты");
    }
}

/// Сверка записи одной сети. Возвращает: сколько направлений не прошло из-за самой монеты.
fn live(ctx: &Ctx, rec: &Value) -> usize {
    let mut dead = 0;
    let rows = rec["rows"].as_array().unwrap();
    assert!(rows.len() >= 10, "пар и направлений {}", rows.len());
    for r in rows {
        let (t0, t1) = (addr(&r["tokens"][0]), addr(&r["tokens"][1]));
        let (tin, tout) = if r["zero_for_one"].as_bool().unwrap() { (t0, t1) } else { (t1, t0) };
        let ok = &r["cases"][0];
        assert_eq!(r["ds_fee_info"], json!([3, 0]), "порог 0 — ставка от суммы не зависит");
        if r["cases"].as_array().unwrap().iter().all(|c| c["status"] == "0x0" && c["error"] != "execution reverted: DeltaSwap: K") {
            dead += 1;
            continue;
        }
        let e = entry(addr(&r["pool"]), (tin, tout), &ok["reserves"], rec["block"].as_u64().unwrap() + 1, r, &r["ds_fee_info"]);
        assert_eq!(e.family.executor_kind, Some(ExecKind::V2));
        assert_eq!((ok["fee"].as_u64(), ok["status"].as_str()), (Some(3000), Some("0x1")));
        assert_eq!(r["cases"][2]["error"], "execution reverted: DeltaSwap: K", "без комиссии пара откатывает");
        let input = num(&ok["input"]);
        let c = call::build(ctx, &[vec![step(&e, tin, tout, input, true, true)]], Address::ZERO, 0).unwrap();
        let data = ArbExecutor::executeCall {
            tokenIn: tin,
            amountIn: U256::ZERO,
            tokenOut: tout,
            minOut: U256::ONE,
            deadline: U256::MAX,
            steps: c.steps,
        };
        assert_eq!(format!("0x{}", alloy_primitives::hex::encode(data.abi_encode())), ok["calldata"].as_str().unwrap());
        assert_eq!(pool_quote::swap(ctx, &e, tin, true, input).unwrap().amount_out, num(&ok["received"]));
    }
    dead
}

#[tokio::test]
async fn the_step_rate_is_the_one_the_pair_charged() {
    let ctx = ctx().await;
    let rec: Value = serde_json::from_str(include_str!("data/first_run_dex_2026-11-26/deltaswap_base.json")).unwrap();
    let b = &rec["historical"];
    assert_ne!(b["ds_fee_info"][1], 0, "запись с порогом");
    let mut seen = std::collections::BTreeSet::new();
    for x in b["wallet"].as_array().unwrap().iter().flat_map(|g| g.as_array().unwrap()) {
        let (tin, tout) = (addr(&x["input"]), addr(&x["output"]));
        let e = entry(Address::repeat_byte(0xd1), (tin, tout), &x["reserves"], b["height"].as_u64().unwrap() + 1, x, &b["ds_fee_info"]);
        let want = U256::from(x["invariant_fee"].as_u64().unwrap() * 1000);
        seen.insert(want);
        let own = vec![step(&e, tin, tout, num(&x["amount"]), true, true)];
        assert_eq!(pips(&call::build(&ctx, &[own], Address::ZERO, 0).unwrap().steps[0]), want);

        // Тот же обмен вторым шагом: сумма — выход первого пула, а не то, что стоит в поручении второго.
        let from = Address::repeat_byte(0x01);
        let mut first = route_common::base("v2_fork_executor", Some(0), Address::repeat_byte(0xd2), from, tin);
        first.pool.state = PoolState::V2 { reserve0: num(&x["amount"]) * U256::from(1000), reserve1: num(&x["amount"]) * U256::from(1000) };
        let near = |v: U256| v >= num(&x["amount"]) * U256::from(998) / U256::from(1000) && v <= num(&x["amount"]);
        let mid = pool_quote::swap(&ctx, &first, from, true, num(&x["amount"])).unwrap().amount_out;
        assert!(near(mid), "{mid}");
        let leg = vec![step(&first, from, tin, num(&x["amount"]), true, false), step(&e, tin, tout, U256::MAX, false, true)];
        assert_eq!(delta_fee::step(&ctx, &leg, 1).unwrap(), delta_fee::at(&ctx, &e, tin, mid).unwrap());
        assert_eq!(pips(&call::build(&ctx, &[leg], Address::ZERO, 0).unwrap().steps[1]), U256::from(delta_fee::at(&ctx, &e, tin, mid).unwrap()));
    }
    assert_eq!(seen.into_iter().collect::<Vec<_>>(), [U256::ZERO, U256::from(3000)]);
}

#[tokio::test]
async fn a_cycle_through_deltaswap_goes_to_the_executor() {
    let p = route_common::parts().await;
    route_common::executor(&p, EXECUTOR).await;
    let rec: Value = serde_json::from_str(include_str!("data/deltaswap_step_2026-12-27.json")).unwrap();
    let r = &rec["rows"][0];
    let (t0, t1) = (addr(&r["tokens"][0]), addr(&r["tokens"][1]));
    let e = entry(addr(&r["pool"]), (t0, t1), &r["cases"][0]["reserves"], rec["block"].as_u64().unwrap() + 1, r, &r["ds_fee_info"]);
    let usable = || Usable { one_share_only: false, gas: 100_000, hook_pct: Decimal::ZERO, tax_pct: Decimal::ZERO, hook: Default::default() };
    let leg = |a: Address, b: Address| Leg { entry: e.clone(), usable: usable(), token_in: a, token_out: b, dec_in: 18, dec_out: 18 };
    assert_eq!(cycle_gate::form(&p.ctx, &[leg(t0, t1), leg(t1, t0)]).unwrap(), Form::Executor(EXECUTOR.parse().unwrap()));
}
