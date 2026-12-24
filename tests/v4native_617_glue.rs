//! Файл: tests/v4native_617_glue.rs
//! Что проверяет: решение 617 — соседние нативные шаги одного Universal Router без оборота ETH (exec/chain_native.rs join):
//! - записи tests/data/v4_native_ur_glue_*_2026-12-24 (scripts/record_native_ur_cells.py --glue: Ethereum, Arbitrum, Base, BSC
//!   Uniswap, BSC PancakeSwap Infinity CL / Bin): команды бота, сложенные join, — байт в байт исполненные; без join — путь с
//!   оборотом той же записи; выход одинаков, роутер пуст, газа меньше не меньше чем на 25 000 и на 1 %;
//! - план сделки (exec/plan.rs build) из двух нативных шагов — V4_SWAP, V4_SWAP, BALANCE_CHECK_ERC20, без запросов к узлу;
//! - стык с обычным шагом и доли с выходом на кошелёк join не меняет.
//!
//! От чего зависит: exec/{chain_native, swap_v4_native, plan, ur}.rs, v4native_node, v4native_rec, route_common.

mod route_common;
mod v4native_node;
mod v4native_rec;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256};
use serde_json::{Value, json as js};

use arb::core::types::PoolRef;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::chain::Step;
use arb::venues::bsc_dex::exec::plan::{self, Order};
use arb::venues::bsc_dex::exec::{chain_native, native_warm, swap_v4_native, ur};
use arb::venues::bsc_dex::pools::key::PoolKey;
use v4native_node::{PERMIT2, set, setup};
use v4native_rec::{entry, json, num, txt};

type Cmds = Vec<(u8, Bytes)>;

fn decode(data: &[u8]) -> Cmds {
    let x = ur::IUniversalRouter::executeCall::abi_decode(data).unwrap();
    x.commands.iter().copied().zip(x.inputs).collect()
}

#[tokio::test]
async fn recorded_paths_are_the_bots() {
    use ur::Format::{Pancake, Uniswap20, Uniswap211};
    let parts = route_common::parts().await;
    let q = parts.quoting();
    let base = q.reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
    for (name, f, want) in [
        ("ethereum", Uniswap211, 8),
        ("arbitrum", Uniswap20, 8),
        ("base", Uniswap211, 8),
        ("bsc_uniswap", Uniswap20, 10),
        ("bsc_infinity", Pancake, 18),
    ] {
        let dir = format!("tests/data/v4_native_ur_glue_{name}_2026-12-24");
        let (rows, calls) = (json(&format!("{dir}/summary.json")), json(&format!("{dir}/calls.json")));
        let pools = json(&format!("{dir}/pools.json"));
        let find = |id: &Value| entry(&base, pools["chosen"].as_array().unwrap().iter().find(|p| p["pool_id"] == *id).unwrap());
        let (rows, calls) = (rows.as_array().unwrap(), calls.as_array().unwrap());
        assert_eq!((rows.len(), calls.len()), (want, want), "{name}");
        for (r, c) in rows.iter().zip(calls) {
            let got = decode(&alloy_primitives::hex::decode(txt(&c["input"])).unwrap());
            let wallet = Address::from_slice(&got.last().unwrap().1[12..32]);
            let qs = r["quotes"].as_array().unwrap();
            let step = |i: usize, amount: U256| {
                let e = find(&r["pools"][i]);
                let (w, t) = (e.pool.token0, e.pool.token1);
                let (token_in, token_out) = if i == 0 { (t, w) } else { (w, t) };
                let o = Order { token_in, token_out, amount_in: amount, min_out: num(&qs[i]) };
                swap_v4_native::commands(&q.ctx, &e, f, &o, (i == 0, i == 1), wallet).unwrap()
            };
            let (mut plan, second) = (step(0, num(&r["amount_in"])), step(1, ur::CONTRACT_BALANCE));
            let case = txt(&r["case"]);
            if case == "path" {
                plan.extend(second);
            } else {
                chain_native::join(&mut plan, second);
                assert_eq!(plan.iter().map(|x| x.0).collect::<Vec<_>>(), [ur::V4_SWAP, ur::V4_SWAP]);
            }
            let skip = usize::from(case.starts_with("tip_"));
            assert_eq!(got[skip..got.len() - 1], plan[..], "{name} {case}: команды бота = исполненные");
            assert_eq!((r["status"].as_u64(), txt(&r["got"])), (Some(1), txt(&r["quoter_out"])), "{name} {case}");
            assert_eq!((txt(&r["router_eth_after"]), txt(&r["router_weth_after"])), ("0", "0"), "{name} {case}");
            assert_eq!(r["min_plus_one_reverted"], true, "{name} {case}");
        }
        let pairs = rows.iter().filter(|r| !txt(&r["case"]).starts_with("tip_")).collect::<Vec<_>>();
        for p in pairs.chunks(2) {
            assert_eq!((txt(&p[0]["case"]), txt(&p[1]["case"])), ("path", "path_glue"));
            assert_eq!((&p[0]["pools"], &p[0]["got"]), (&p[1]["pools"], &p[1]["got"]), "{name}: выход тот же");
            let (a, b) = (p[0]["gas"].as_u64().unwrap(), p[1]["gas"].as_u64().unwrap());
            assert!(a >= b + 25_000 && (a - b) * 100 > a, "{name}: газ {a} → {b}");
        }
    }
}

#[tokio::test]
async fn deal_plan_goes_without_wrapping() {
    let (p, e, n) = setup("x-617", "uniswap_v4", PERMIT2).await;
    let (dex, venue) = (|| Scope::Dex("x-617".into()), || Scope::Venue("bsc_dex".into()));
    set(&p, "dex.universal_router_version", dex(), js!("2.0")).await;
    set(&p, "dex.deadline_s", venue(), js!(300)).await;
    set(&p, "dex.approve_unlimited", venue(), js!(true)).await;
    set(&p, "dex.permit2_expiration_s", venue(), js!(3600)).await;
    assert!(!native_warm::once(&p.ctx).await);
    n.taken();
    let mut to_cake = e.clone();
    let Some(PoolKey::Uniswap(k)) = to_cake.key.as_mut() else { panic!("ключ Uniswap V4") };
    k.currency1 = route_common::CAKE;
    to_cake.pool.token1 = route_common::CAKE;
    let step = |x: &arb::venues::bsc_dex::pools::registry::Entry, first: bool| {
        let (w, t) = (x.pool.token0, x.pool.token1);
        let (token_in, token_out) = if first { (t, w) } else { (w, t) };
        let amount_in = if first { U256::from(1_000u64) } else { ur::CONTRACT_BALANCE };
        let order = Order { token_in, token_out, amount_in, min_out: U256::from(7u8) };
        Step { entry: x.clone(), order, from_wallet: first, to_wallet: !first }
    };
    let steps = [step(&e, true), step(&to_cake, false)];
    let wallet = Address::repeat_byte(0xa1);
    let data = plan::build(&p.ctx, &steps, wallet, 1_800_000_000, true).await.unwrap().data(U256::ZERO);
    let codes: Vec<u8> = decode(&data).into_iter().map(|x| x.0).collect();
    assert_eq!(codes, [ur::V4_SWAP, ur::V4_SWAP, ur::BALANCE_CHECK_ERC20]);
    assert_eq!(n.taken(), Vec::<String>::new(), "0 запросов");
}

/// Стык нативного и обычного шага, выход доли на кошелёк, разворот с минимумом — команды складываются как были.
#[test]
fn other_joints_are_untouched() {
    let all = ur::CONTRACT_BALANCE;
    let swap = (ur::V4_SWAP, Bytes::from(vec![1u8]));
    let wrap = |to: Address| (ur::WRAP_ETH, ur::native(to, all));
    let unwrap = |min: U256| (ur::UNWRAP_WETH, ur::native(ur::ADDRESS_THIS, min));
    let v3 = (ur::V3_SWAP_EXACT_IN, Bytes::from(vec![2u8]));
    for (a, b) in [
        (vec![swap.clone(), wrap(ur::ADDRESS_THIS)], vec![v3.clone()]),
        (vec![v3], vec![unwrap(U256::ZERO), swap.clone()]),
        (vec![swap.clone(), wrap(Address::repeat_byte(1))], vec![unwrap(U256::ZERO), swap.clone()]),
        (vec![swap.clone(), wrap(ur::ADDRESS_THIS)], vec![unwrap(U256::from(1u8)), swap.clone()]),
        (Vec::new(), vec![unwrap(U256::ZERO), swap]),
    ] {
        let mut plan = a.clone();
        chain_native::join(&mut plan, b.clone());
        assert_eq!(plan, [a, b].concat());
    }
}
