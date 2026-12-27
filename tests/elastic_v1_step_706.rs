//! Файл: tests/elastic_v1_step_706.rs
//! Что проверяет: решение 706 — KyberSwap Elastic Legacy (вид kyber_elastic_v1, Arbitrum) исполняется шагом ELASTIC (8) принятого
//! исполнителя. Запись — живые пулы фабрики v1, eth_simulateV1 с кодом движка v6/v7 (tests/data/elastic_v1_step_2026-12-27.json,
//! scripts/record_elastic_v1_step_1227.py): данные вызова бота побайтно равны записанным, обмен прошёл, полученное равно ответу
//! QuoterV2 v1 (с ним же побайтно сверена математика бота — tests/arbitrum_kyber_elastic_v1_live.rs).
//!
//! Кто вызывает: cargo test. От чего зависит: tests/route_common, arb::venues::bsc_dex::{exec, pools}. Моков нет.

mod route_common;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256};
use serde_json::{Value, json};

use arb::core::types::PoolState;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::chain::Step;
use arb::venues::bsc_dex::exec::executor::{abi::ArbExecutor, call, code::Version, entry};
use arb::venues::bsc_dex::exec::plan::Order;
use arb::venues::bsc_dex::pools::exec_callback;
use arb::venues::bsc_dex::pools::exec_kind::ExecKind;

const KIND: &str = "kyber_elastic_v1";

fn num(v: &Value) -> U256 {
    v.as_str().unwrap().parse().unwrap()
}

fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}

#[tokio::test]
async fn live_arbitrum_pools_take_the_accepted_elastic_step() {
    let ctx = route_common::ctx().await;
    ctx.settings.set("dex.deadline_s", Scope::Venue("bsc_dex".into()), Some(json!(60)), "тест").await.unwrap();
    let rec: Value = serde_json::from_str(include_str!("data/elastic_v1_step_2026-12-27.json")).unwrap();
    assert_eq!(rec["chain_id"], 42161);
    let rows = rec["rows"].as_array().unwrap();
    assert!(rows.len() >= 40, "обменов {}", rows.len());
    for r in rows {
        let (token_in, token_out) = (addr(&r["token_in"]), addr(&r["token_out"]));
        let fee = u32::try_from(r["fee"].as_u64().unwrap()).unwrap();
        let mut e = route_common::base(KIND, None, addr(&r["pool"]), token_in, token_out);
        e.pool.state = PoolState::Elastic { sqrt_price_x96: U256::ONE, tick: 0, base_l: 1, reinvest_l: 1, fee_units: fee };
        assert_eq!(entry::fits(&ctx, &e).unwrap(), (ExecKind::Elastic, addr(&r["pool"])));
        let order = Order { token_in, token_out, amount_in: num(&r["input"]), min_out: U256::ONE };
        let step = Step { entry: e, order, from_wallet: true, to_wallet: true };
        let c = call::build(&ctx, &[vec![step]], Address::ZERO, 0).unwrap();
        let data = ArbExecutor::executeCall {
            tokenIn: token_in,
            amountIn: U256::ZERO,
            tokenOut: token_out,
            minOut: U256::ONE,
            deadline: U256::MAX,
            steps: c.steps,
        };
        assert_eq!(format!("0x{}", alloy_primitives::hex::encode(data.abi_encode())), r["calldata"].as_str().unwrap());
        assert_eq!((&r["status"], &r["received"]), (&json!("0x1"), &r["quoter"]), "{}", r["pool"]);
    }
}

#[test]
fn the_step_needs_the_fifth_executor() {
    let need = exec_callback::since(ExecKind::Elastic);
    assert!(exec_callback::step_absent(ExecKind::Elastic, need).is_none());
    assert!(need <= Version::V5, "у принятых исполнителей Arbitrum шаг есть");
}
