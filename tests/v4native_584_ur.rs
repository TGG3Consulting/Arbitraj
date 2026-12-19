//! Файл: tests/v4native_584_ur.rs
//! Что проверяет: решение 584, часть 2 (A, Universal Router) на записи маршрута routes_2026-10-29 (route_common::parts):
//! - И1: команды обычных шагов через exec/chain_native.rs — байт в байт прежняя одна команда chain::routed_command
//!   (exec/plan.rs, universal.rs, bundle.rs — push → extend того же одного элемента) для всех шести пулов записи (V2 / V3
//!   PancakeSwap и Uniswap), обеих сторон, первым / средним / последним шагом, во всех форматах UR BSC;
//! - нативный пул (пул записи WBNB/USDT с ключом Uniswap V4 currency0 = 0): dex.v4_native_exec не задана — NoRoute с
//!   прежним текстом v4_native::refusal; S = да без записи З3 — NoRoute с причиной ворот UR;
//! - четыре клетки exec/swap_v4_native.rs (design.md §3 A1): порядок команд и действий V4_SWAP, вход PERMIT2_TRANSFER_FROM
//!   (обёртка, ADDRESS_THIS, сумма), UNWRAP / WRAP — по официальным входам Dispatcher.sol / Payments.sol;
//! - решение 62 (И6): монета сделки нативная и нативный пул на пути — отказ «решение 62».
//!
//! Что ждёт записи: З3 / З4 (eth_simulateV1 четырёх клеток и настоящие транзакции UR Ethereum) — сверка calldata клеток с
//! записанными input и итогом симуляции; без них клетки проверены по официальным исходникам (Commands.sol, Dispatcher.sol,
//! Actions.sol), не исполнением.
//! От чего зависит: exec/{chain, chain_native, swap_v4_native, ur, plan}.rs, pools/{v4_native, v4_native_gate}.rs.

mod route_common;

use alloy::sol_types::SolValue;
use alloy_primitives::aliases::I24;
use alloy_primitives::{Address, Bytes, U256};
use serde_json::json;

use arb::core::types::PoolRef;
use arb::gateway::errors::ErrorCode;
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::exec::chain::{self, Step};
use arb::venues::bsc_dex::exec::plan::Order;
use arb::venues::bsc_dex::exec::{chain_native, swap_v4_native, ur};
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::key::{PoolKey, UniswapPoolKeyData};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::v4_native;
use arb::venues::bsc_dex::pools::v4_native_gate::SWITCH;

const WALLET: Address = Address::repeat_byte(0xa1);
const TARGET: (Address, Address) = (Address::repeat_byte(0x11), Address::repeat_byte(0x22));

fn step(e: &Entry, tin: Address, tout: Address, (from_wallet, to_wallet): (bool, bool)) -> Step {
    Step {
        entry: e.clone(),
        order: Order {
            token_in: tin,
            token_out: tout,
            amount_in: if from_wallet { U256::from(10u64).pow(U256::from(18u64)) } else { ur::CONTRACT_BALANCE },
            min_out: U256::from(12345u64),
        },
        from_wallet,
        to_wallet,
    }
}

/// Пул записи WBNB/USDT как нативный Uniswap V4 (ключ (0x0, USDT), обёртка WBNB на месте currency0 — v4_native.rs).
fn native(base: &Entry) -> Entry {
    let key = PoolKey::Uniswap(UniswapPoolKeyData {
        currency0: Address::ZERO,
        currency1: route_common::USDT,
        fee: 3000,
        tick_spacing: I24::try_from(60i32).unwrap(),
        hooks: Address::ZERO,
    });
    let mut e = base.clone();
    e.family = families::make("x-584-ur", "uniswap_v4").unwrap();
    e.pool.reference = PoolRef::Singleton { manager: Address::repeat_byte(0x4e), id: key.id() };
    e.pool.token0 = route_common::WBNB;
    e.pool.token1 = route_common::USDT;
    e.key = Some(key);
    e
}

#[tokio::test]
async fn plain_steps_byte_for_byte() {
    let p = route_common::parts().await;
    let q = p.quoting();
    let pools = [
        route_common::CAKE_USDT_PCS,
        route_common::CAKE_USDT_UNI,
        route_common::CAKE_WBNB_PCS,
        route_common::WBNB_USDT_V2,
        route_common::CAKE_BTCB_UNI,
        route_common::BTCB_WBNB_PCS,
    ];
    let mut n = 0;
    for a in pools {
        let e = q.reg.get(&PoolRef::Contract(a)).expect("пул записи");
        assert!(!v4_native::is_native(&e));
        for (tin, tout) in [(e.pool.token0, e.pool.token1), (e.pool.token1, e.pool.token0)] {
            for ends in [(true, true), (true, false), (false, false), (false, true)] {
                for f in [ur::Format::Pancake, ur::Format::PancakeV3, ur::Format::Uniswap20, ur::Format::Uniswap211] {
                    let s = step(&e, tin, tout, ends);
                    let old = chain::routed_command(&q.ctx, &s, f, WALLET, TARGET).await;
                    let new = chain_native::commands(&q.ctx, &s, f, WALLET, TARGET).await;
                    match (old, new) {
                        (Ok(o), Ok(v)) => assert_eq!(v, vec![o], "одна та же команда"),
                        (Err(o), Err(v)) => assert_eq!((o.code, o.message), (v.code, v.message)),
                        (o, v) => panic!("итог разошёлся: {o:?} / {v:?}"),
                    }
                    n += 1;
                }
            }
        }
    }
    assert_eq!(n, 6 * 2 * 4 * 4);
}

#[tokio::test]
async fn native_step_gate_and_cells() {
    let p = route_common::parts().await;
    let q = p.quoting();
    let base = q.reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
    let e = native(&base);
    let (w, usdt) = (route_common::WBNB, route_common::USDT);
    let f = ur::Format::Uniswap20;
    // S не задана — прежний отказ.
    let s = step(&e, w, usdt, (true, true));
    let err = chain_native::commands(&q.ctx, &s, f, WALLET, TARGET).await.unwrap_err();
    assert_eq!((err.code, err.message.contains(&v4_native::refusal(&e).unwrap())), (ErrorCode::NoRoute, true));
    // S = да, записи З3 нет — отказ ворот UR.
    p.ctx.settings.set(SWITCH, Scope::Dex("x-584-ur".into()), Some(json!(true)), "тест").await.unwrap();
    let err = chain_native::commands(&q.ctx, &s, f, WALLET, TARGET).await.unwrap_err();
    assert!(err.code == ErrorCode::NoRoute && err.message.contains("З3"), "{}", err.message);
    // Клетки (команды строятся и без ворот — проверка кодирования).
    let cmds = |tin, tout, ends| {
        swap_v4_native::commands(&q.ctx, &e, f, &step(&e, tin, tout, ends).order, ends, WALLET)
            .unwrap()
            .into_iter()
            .map(|(c, _)| c)
            .collect::<Vec<u8>>()
    };
    assert_eq!(cmds(w, usdt, (true, true)), vec![ur::PERMIT2_TRANSFER_FROM, ur::UNWRAP_WETH, ur::V4_SWAP]);
    assert_eq!(cmds(w, usdt, (false, false)), vec![ur::UNWRAP_WETH, ur::V4_SWAP]);
    assert_eq!(cmds(usdt, w, (true, true)), vec![ur::V4_SWAP, ur::WRAP_ETH]);
    assert_eq!(cmds(usdt, w, (false, false)), vec![ur::V4_SWAP, ur::WRAP_ETH]);
    let first = swap_v4_native::commands(&q.ctx, &e, f, &step(&e, w, usdt, (true, true)).order, (true, true), WALLET).unwrap();
    let amount = U256::from(10u64).pow(U256::from(18u64));
    assert_eq!(first[0].1, Bytes::from((w, ur::ADDRESS_THIS, amount).abi_encode_params()), "PERMIT2_TRANSFER_FROM(обёртка, роутер, сумма)");
    assert_eq!(first[1].1, ur::native(ur::ADDRESS_THIS, amount), "UNWRAP_WETH(роутер, сумма)");
    let (actions, _): (Bytes, Vec<Bytes>) = <(Bytes, Vec<Bytes>)>::abi_decode_params(&first[2].1).unwrap();
    assert_eq!(actions.to_vec(), vec![0x0b, 0x06, 0x0f], "SETTLE(0x0), SWAP, TAKE_ALL");
    let recv = swap_v4_native::commands(&q.ctx, &e, f, &step(&e, usdt, w, (false, true)).order, (false, true), WALLET).unwrap();
    let (actions, params): (Bytes, Vec<Bytes>) = <(Bytes, Vec<Bytes>)>::abi_decode_params(&recv[0].1).unwrap();
    assert_eq!(actions.to_vec(), vec![0x0b, 0x06, 0x0e], "получаем нативную не первым: SETTLE(вход, CB), SWAP, TAKE(0x0)");
    assert_eq!(params[0], Bytes::from((usdt, ur::CONTRACT_BALANCE, false).abi_encode_params()));
    assert_eq!(params[2], Bytes::from((Address::ZERO, ur::ADDRESS_THIS, U256::ZERO).abi_encode_params()));
    assert_eq!(recv[1].1, ur::native(WALLET, ur::CONTRACT_BALANCE), "WRAP_ETH(кошелёк, весь ETH роутера)");
    // Не тот формат — отказ.
    assert!(swap_v4_native::commands(&q.ctx, &e, ur::Format::Pancake, &s.order, (true, true), WALLET).is_err());
    // Решение 62.
    let err = chain_native::refuse_62(&q.ctx, &[vec![s]]).unwrap_err();
    assert!(err.message.contains("решение 62"));
}
