//! Файл: tests/qpause_581_deny.rs
//! Что делает: решение 581 (Б, T7) — запрет видов правила «в нашу сторону» (check/quoter_favour.rs deny) на записях:
//! SashimiSwap решения 580 (RouterLedger, блок 26 494 988); Temple Ethereum (temple_registry_ethereum.json, тот же
//! блок); пул с крючком без лесенки (решение 592) — ключ Infinity CL записи hook_pools_2026-11-16; DODO DVM —
//! состояние getPMMStateForCall и комиссии записи dodo_kjudge_2026-11-16; V2-форк без роутера — пара dao_swap записи
//! v2_fork_executor_2026-11-15 (резервы getReserves); TopazCl и LLAMMA (Р3-Б1) — вид на записи Sashimi; виртуальный
//! квотер; налоги — живой случай FLOKI 04.11 (0,3 % при допуске 0,1 %), не измерены — запрет, 0 — допуск (AAVE V3
//! записи 2026-10-25).
//! Кто вызывает: cargo test.
//! От чего зависит: tests/router_ledger_common, tests/depth_common, tests/native_common, tests/hook_pools_common,
//! arb::venues::bsc_dex::{check::quoter_favour, pools::{families, hooks, key, abi_dodo}}.

mod depth_common;
mod hook_pools_common;
mod native_common;
mod router_ledger_common;

use alloy::sol_types::SolCall;
use alloy_primitives::{Address, U256};
use rust_decimal::Decimal;
use serde_json::Value;

use arb::core::types::{PmmData, PoolRef, PoolState, Side, TempleState};
use arb::venues::bsc_dex::check::quoter_favour::deny;
use arb::venues::bsc_dex::check::state::PoolTaxes;
use arb::venues::bsc_dex::pools::abi_dodo::IDodoPool;
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::hooks::info;
use arb::venues::bsc_dex::pools::key::{InfinityPoolKeyData, PoolKey};
use arb::venues::bsc_dex::pools::registry::Entry;

use router_ledger_common as rl;

fn d(s: &str) -> Decimal {
    s.parse().unwrap()
}

fn taxes(buy: &str, sell: Option<&str>, transfer: &str) -> PoolTaxes {
    PoolTaxes { one_share_only: false, buy_pct: d(buy), sell_pct: sell.map(d), transfer_pct: d(transfer) }
}

fn json(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap()
}

fn hex(s: &str) -> Vec<u8> {
    alloy_primitives::hex::decode(s.trim_start_matches("0x")).unwrap()
}

/// Ответ eth_call записи DODO: контракт и селектор.
fn dodo_call(calls: &[Value], to: &str, sel: &str) -> Vec<u8> {
    let c = calls.iter().find(|c| {
        c["method"] == "eth_call"
            && c["params"][0]["to"].as_str().unwrap_or_default().eq_ignore_ascii_case(to)
            && c["params"][0]["data"].as_str().unwrap_or_default().starts_with(sel)
    });
    hex(c.unwrap()["result"].as_str().unwrap())
}

#[test]
fn deny_on_recorded_pools() {
    let zero = taxes("0", Some("0"), "0");
    let why = |e: &Entry, t: Option<&PoolTaxes>, s: Side, v: bool| deny(e, t, s, d("0.1"), v, None);
    // Решение 580: выплата из кассы роутера.
    let reg = rl::registry();
    let ledger = rl::entry(&reg, rl::pool(&reg, rl::UNI_WETH), "v2_router_ledger_v5");
    assert!(why(&ledger, Some(&zero), Side::Buy, false).unwrap().contains("580"));
    for (kind, word) in [("topaz_cl", "TopazCl"), ("llamma_lending", "LLAMMA")] {
        let mut e = ledger.clone();
        e.family = families::make("t581", kind).unwrap();
        assert!(why(&e, Some(&zero), Side::Sell, false).unwrap().contains(word), "{kind}");
    }
    // Пул с крючком: ключ первого пула записи, группа — по правилу бота.
    let rec = hook_pools_common::load();
    let p = rec.pools.values().next().unwrap();
    let mut hooked = native_common::entry("pancakeswap_infinity_cl", None);
    (hooked.pool.token0, hooked.pool.token1) = (p.currency0, p.currency1);
    hooked.pool.hooks = Some(info(&PoolKey::Infinity(InfinityPoolKeyData {
        currency0: p.currency0,
        currency1: p.currency1,
        hooks: p.hooks,
        manager: p.manager,
        fee: p.fee,
        parameters: p.parameters,
    })));
    assert!(why(&hooked, Some(&zero), Side::Buy, false).unwrap().contains("нет измеренной лесенки стороны"));
    // DODO DVM WBNB: состояние и комиссии на блоке записи (ориентации base в записи нет — запрет её не читает).
    let calls = json("tests/data/dodo_kjudge_2026-11-16/raw_rpc.json");
    let calls = calls.as_array().unwrap();
    let pool = "0x426808dd448d10eb7e4ae4b5dd4578aabbc30cd5";
    let st = IDodoPool::getPMMStateForCallCall::abi_decode_returns(&dodo_call(calls, pool, "0xfd1ed7e9")).unwrap();
    let fee = IDodoPool::getUserFeeRateCall::abi_decode_returns(&dodo_call(calls, pool, "0x44096609")).unwrap();
    let mut dodo = native_common::entry("dodo_dvm", None);
    dodo.pool.reference = PoolRef::Contract(pool.parse().unwrap());
    dodo.pool.state = PoolState::Pmm(Box::new(PmmData {
        i: st.i,
        k: st.K,
        b: st.B,
        q: st.Q,
        b0: st.B0,
        q0: st.Q0,
        r: st.R.to::<u8>(),
        lp_fee_rate: fee.lpFeeRate,
        mt_fee_rate: fee.mtFeeRate,
        base_is_token0: true,
    }));
    assert!(why(&dodo, Some(&zero), Side::Buy, false).unwrap().contains("DODO"));
    // V2-форк без роутера: пара dao_swap и её getReserves на блоке 133 619 188.
    let v2 = json("tests/data/v2_fork_executor_2026-11-15/pairs.json");
    let m = &v2["dex"]["dao_swap"];
    let r = hex(m["ok"][0]["returnData"].as_str().unwrap());
    let mut fork = native_common::entry("v2_fork_executor", None);
    fork.family = families::make("dao_swap", "v2_fork_executor").unwrap();
    fork.pool.reference = PoolRef::Contract(m["pair"].as_str().unwrap().parse().unwrap());
    fork.pool.token0 = m["token0"].as_str().unwrap().parse().unwrap();
    fork.pool.token1 = m["token1"].as_str().unwrap().parse().unwrap();
    let (r0, r1) = (U256::from_be_slice(&r[0..32]), U256::from_be_slice(&r[32..64]));
    fork.pool.state = PoolState::V2 { reserve0: r0, reserve1: r1 };
    assert!(why(&fork, Some(&zero), Side::Sell, false).unwrap().contains("V2-форк"));
    // Temple: касса роутера на несколько пар — запись Ethereum на блоке 26 494 988.
    let j: Value = serde_json::from_str(include_str!("data/first_run_dex_2026-11-26/temple_registry_ethereum.json")).unwrap();
    let a = |s: &str| j[s].as_str().unwrap().parse::<Address>().unwrap();
    let n = |v: &Value| v.as_str().unwrap().parse::<U256>().unwrap();
    let two = |s: &str| [n(&j[s][0]), n(&j[s][1])];
    let (plain, _, _) = depth_common::aave_v3(&depth_common::rec());
    let mut temple = plain.clone();
    temple.family = families::make("t581", "temple").unwrap();
    temple.pool.state = PoolState::Temple(Box::new(TempleState {
        pair: a("pair"),
        router: a("router"),
        temple: a("temple"),
        stable: a("stable"),
        defend: a("defend"),
        reserves: two("reserves"),
        balances: two("balances"),
        ratio: Some(two("ratio")),
        defense_balance: n(&j["defense_balance"]),
        amm_authorized: true,
    }));
    assert!(why(&temple, Some(&zero), Side::Buy, false).unwrap().contains("Temple"));
    // AAVE V3: без запрета при налогах 0; виртуальный квотер — запрет; налоги — не измерены / выше допуска — запрет.
    assert_eq!(why(&plain, Some(&zero), Side::Buy, false), None);
    assert!(why(&plain, Some(&zero), Side::Buy, true).unwrap().contains("виртуальный"));
    assert!(why(&plain, None, Side::Buy, false).unwrap().contains("не измерены"));
    let floki = taxes("0", Some("0.3"), "0");
    assert!(why(&plain, Some(&taxes("0", None, "0")), Side::Sell, false).is_some());
    assert!(why(&plain, Some(&floki), Side::Sell, false).is_some());
    assert_eq!(why(&plain, Some(&floki), Side::Buy, false), None);
    assert!(why(&plain, Some(&taxes("0", Some("0"), "0.3")), Side::Buy, false).is_some());
}
