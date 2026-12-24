//! Файл: tests/v4native_584_ur_record.rs
//! Что проверяет: решение 584 — записи З3 (Ethereum), ЗИ3 (BSC: Universal Router Uniswap 2.0 и PancakeSwap Infinity), Arbitrum One и Base,
//! tests/data/v4_native_ur_*_2026-12-23 (scripts/record_native_ur_cells.py), и PancakeSwap Infinity на Base (24.12, решение 617):
//! - правило pools/v4_native_ur.rs judge принимает каждую; виды пулов — v4; v4; infinity_cl и infinity_bin; v4; v4; infinity_cl; хеш кода роутера
//!   записи = выгруженный код (tests/data/v4native_codes_2026-12-23);
//! - порча записи: остаток ETH / WETH на роутере, получено ≠ квотер, контроль «+ 1» прошёл, нет клетки, откат — вид или запись
//!   не принята; Infinity Bin без своих клеток закрыт при принятом Infinity CL;
//! - кодирование: команды нативных шагов бота (exec/swap_v4_native.rs commands) для пула, сумм и минимумов записи — байт в
//!   байт команды записанной транзакции (calls.json), т. е. исполнено на коде роутера сети ровно то, что строит бот.
//!
//! От чего зависит: pools/v4_native_ur.rs, exec/{swap_v4_native, ur}.rs, route_common (окружение), v4native_rec.

mod route_common;
mod v4native_rec;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, Bytes, U256, keccak256};
use serde_json::Value;

use arb::core::types::PoolRef;
use arb::venues::bsc_dex::exec::plan::Order;
use arb::venues::bsc_dex::exec::{swap_v4_native, ur};
use arb::venues::bsc_dex::pools::v4_native_ur::{SOURCES, accepted, judge};
use v4native_rec::{entry, json, num, txt};

#[test]
fn records_accepted_by_rule() {
    let codes = "tests/data/v4native_codes_2026-12-23";
    let want = [
        (1u64, vec!["v4"], "ethereum/ur_uniswap_2_1_2"),
        (56, vec!["v4"], "bsc/ur_uniswap"),
        (56, vec!["infinity_cl", "infinity_bin"], "bsc/ur_pancake_infinity"),
        (42161, vec!["v4"], "arbitrum/ur_uniswap"),
        (8453, vec!["v4"], "base/ur_uniswap_2_1_2"),
        (8453, vec!["infinity_cl"], "base_infinity/ur_pancake_infinity"),
    ];
    assert_eq!(accepted().len(), want.len());
    for (a, (chain, fams, code)) in accepted().iter().zip(want) {
        let hex = std::fs::read_to_string(format!("{codes}/{code}.runtime.hex")).unwrap();
        assert_eq!((a.chain, &a.families), (chain, &fams));
        assert_eq!(a.code, keccak256(alloy_primitives::hex::decode(hex.trim()).unwrap()), "{code}: код роутера записи");
    }
}

#[test]
fn spoiled_record_is_refused() {
    let (_, readme, summary) = SOURCES[2];
    let rows: Vec<Value> = serde_json::from_str(summary).unwrap();
    let spoil = |family: &str, case: &str, key: &str, v: Value| {
        let mut r = rows.clone();
        for x in r.iter_mut().filter(|x| x["family"] == family && x["case"] == case) {
            x[key] = v.clone();
        }
        judge(readme, &serde_json::to_string(&r).unwrap())
    };
    for (case, key, v) in [
        ("pay_first", "router_eth_after", Value::from("1")),
        ("recv_first", "router_weth_after", Value::from("1")),
        ("pay_next", "got", Value::from("1")),
        ("recv_next", "min_plus_one_reverted", Value::from(false)),
        ("recv_next", "got_eq_swap_credit", Value::from(false)),
        ("pay_next", "case", Value::from("other")),
    ] {
        let a = spoil("infinity_bin", case, key, v).expect("Infinity CL принят");
        assert_eq!(a.families, ["infinity_cl"], "{case} {key}: Infinity Bin без клетки закрыт");
    }
    assert!(spoil("infinity_cl", "path", "status", Value::from(0)).is_err(), "откат — запись не принимается");
    let only = readme.replace("- chainId:", "- chain:");
    assert!(judge(&only, summary).is_err(), "без строки chainId");
}

#[tokio::test]
async fn recorded_calldata_is_the_bots() {
    let parts = route_common::parts().await;
    let q = parts.quoting();
    let base = q.reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
    use ur::Format::{Pancake, Uniswap20, Uniswap211};
    let formats = [Uniswap211, Uniswap20, Pancake, Uniswap20, Uniswap211, Pancake];
    assert_eq!(formats.len(), SOURCES.len(), "у каждой записи свой формат команд");
    for ((dir, _, _), f) in SOURCES.iter().zip(formats) {
        let (rows, calls) = (json(&format!("{dir}/summary.json")), json(&format!("{dir}/calls.json")));
        let pools = json(&format!("{dir}/pools.json"));
        let find = |id: &Value| entry(&base, pools["chosen"].as_array().unwrap().iter().find(|p| p["pool_id"] == *id).unwrap());
        let mut n = 0;
        for (r, c) in rows.as_array().unwrap().iter().zip(calls.as_array().unwrap()) {
            assert_eq!((&r["case"], &r["pool_id"]), (&c["case"], &c["pool_id"]));
            let input = alloy_primitives::hex::decode(txt(&c["input"])).unwrap();
            let x = ur::IUniversalRouter::executeCall::abi_decode(&input).unwrap();
            let got: Vec<(u8, Bytes)> = x.commands.iter().copied().zip(x.inputs).collect();
            // Кошелёк — владелец проверки баланса, последней команды плана.
            let wallet = Address::from_slice(&got.last().unwrap().1[12..32]);
            let case = txt(&r["case"]);
            let (first, qs) = (case.ends_with("first"), r["quotes"].as_array().unwrap());
            let step = |id: &Value, pay: bool, amount: U256, min: U256, ends: (bool, bool)| {
                let e = find(id);
                let (w, t) = (e.pool.token0, e.pool.token1);
                let (token_in, token_out) = if pay { (w, t) } else { (t, w) };
                let o = Order { token_in, token_out, amount_in: amount, min_out: min };
                swap_v4_native::commands(&q.ctx, &e, f, &o, ends, wallet).unwrap()
            };
            let all = ur::CONTRACT_BALANCE;
            let want = if case == "path" {
                let mut a = step(&r["pools"][0], false, num(&r["amount_in"]), num(&qs[0]), (true, false));
                a.extend(step(&r["pools"][1], true, all, num(&qs[1]), (false, true)));
                a
            } else {
                let amount = if first { num(&r["amount_in"]) } else { all };
                step(&r["pool_id"], case.contains("pay_"), amount, num(&r["quoter_out"]), (first, true))
            };
            // До нативного шага — платёж (tip_*) или обмен V3 (*_next); после — BALANCE_CHECK_ERC20.
            let skip = usize::from(case.starts_with("tip_") || case.ends_with("_next"));
            assert_eq!(got[skip..got.len() - 1], want[..], "{dir} {case}: команды бота = исполненные");
            assert_eq!(got.last().unwrap().0, ur::BALANCE_CHECK_ERC20);
            n += 1;
        }
        assert!(n >= 16, "{dir}: клеток {n}");
    }
}
