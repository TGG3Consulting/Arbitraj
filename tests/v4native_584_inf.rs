//! Файл: tests/v4native_584_inf.rs
//! Что проверяет: решение 584, дополнение И (PancakeSwap Infinity с нативным BNB) на записях:
//! - справочник (запись индексатора indexers_2026-10-24, страница CAKE: два пула Infinity CAKE / нативный BNB): без
//!   dex.v4_native_exec — native_rows пусто, вид и relevant побайтно прежние (ИИ1); с разрешением для области Infinity — ровно
//!   эти две строки, 0x0 → обёртка, dex_id — ключ области; встречная-обёртка не в подписке — строк нет; взятая строка в
//!   виде — со своим итогом проверки, не «не поддержан» (Н-И2);
//! - записи BSC 19.12.2026 (tests/data/v4native_bsc_2026-12-19): в initialize_pools.json число нативных без крючка — как в
//!   scale.json (CL 363, Bin 0, V4 96); ключи с currency0 = 0 у Infinity — нативные только у видов CL / Bin (applies_inf);
//! - клетки Universal Router Infinity (exec/swap_v4_native.rs) на ключе BNB/CAKE из документации PancakeSwap: только формат
//!   pancakeswap_infinity; действия CL 0x06 / Bin 0x1c, SETTLE / TAKE валюты 0x0; InfSingle — ключ как есть;
//! - шаг исполнителя (pool_gate_native.rs): без S — прежняя причина («нативная валюта»); нативный Infinity — классы 20N / 21N в CLASSES.
//!
//! Исполнение клеток Infinity — запись ЗИ3 (tests/v4native_584_ur_record.rs), приёмка v7 — tests/v4native_584_v7.rs.
//! От чего зависит: directory/{mod, native_rows, view}.rs, pools/{v4_native, families, key}.rs, exec/{swap_v4_native, ur}.rs.

mod route_common;

use std::collections::HashSet;
use std::str::FromStr;

use alloy::sol_types::SolValue;
use alloy_primitives::{Address, B256, Bytes, U256};
use serde_json::{Value, json};

use arb::core::types::{DirectoryStatus, PoolKind, PoolRef};
use arb::settings::scope::Scope;
use arb::venues::bsc_dex::directory::{Directory, TokenEntry, gt_parse};
use arb::venues::bsc_dex::exec::executor::entry;
use arb::venues::bsc_dex::exec::executor::live_rule::{CLASSES, Class, Hook};
use arb::venues::bsc_dex::exec::plan::Order;
use arb::venues::bsc_dex::exec::{swap_v4_native, ur};
use arb::venues::bsc_dex::pools::families;
use arb::venues::bsc_dex::pools::key::{InfinityPoolKeyData, PoolKey};
use arb::venues::bsc_dex::pools::registry::Entry;
use arb::venues::bsc_dex::pools::v4_native;
use arb::venues::bsc_dex::pools::v4_native_gate::SWITCH;

const DATA: &str = "tests/data/v4native_bsc_2026-12-19";
const WALLET: Address = Address::repeat_byte(0xa1);

fn addr(s: &str) -> Address {
    Address::from_str(s).unwrap()
}

fn json_file(path: &str) -> Value {
    serde_json::from_str(&std::fs::read_to_string(path).expect("файл записи")).expect("JSON")
}

/// Справочник со страницей CAKE записи индексатора и подпиской `quotes`.
fn directory(quotes: &[Address]) -> (Directory, Address) {
    let all = json_file("tests/data/indexers_2026-10-24/arb_indexers_2026-10-24.json");
    let list = gt_parse::pools(all["gt_pools_CAKE_p1"]["body"].as_str().unwrap()).unwrap();
    let cake = addr("0x0E09FaBB73Bd3Ade0a17ECC321fD13a19e81cE82");
    let d = Directory::default();
    d.with(|s| {
        s.quotes = quotes.iter().copied().collect::<HashSet<_>>();
        s.tokens.insert(cake, TokenEntry { ticker: "CAKE".into(), pools: list, pages: 1, ..Default::default() });
    });
    (d, cake)
}

#[test]
fn directory_native_rows_only_with_switch() {
    let (usdt, wbnb) = (addr("0x55d398326f99059ff775485246999027b3197955"), addr("0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c"));
    let (d, cake) = directory(&[usdt, wbnb]);
    let before = format!("{:?}", d.view_with_native(None, None, (None, None), Some("BNB")));
    assert!(d.native_rows(|_| None).is_empty(), "без включателя нативных строк нет");
    assert_eq!(d.relevant().len(), 10, "relevant прежний (запись: CAKE/USDT 6 + CAKE/WBNB 4)");
    let inf = |k: &str| k.starts_with("pancakeswap-infinity").then_some(wbnb);
    let rows = d.native_rows(inf);
    assert_eq!(rows.len(), 2, "два пула Infinity CAKE / нативный BNB записи");
    for (token, p) in &rows {
        assert_eq!(*token, cake);
        assert!(p.dex_id.starts_with("pancakeswap-infinity") && p.pool.len() == 66, "{p:?}");
        assert!((p.base == cake && p.quote == wbnb) || (p.base == wbnb && p.quote == cake), "0x0 → обёртка");
    }
    // Обёртка не в подписке — строка не нужна.
    let (only_usdt, _) = directory(&[usdt]);
    assert!(only_usdt.native_rows(inf).is_empty());
    // Вид без итога проверки — побайтно прежний; взятая строка — со своим итогом (Н-И2).
    assert_eq!(format!("{:?}", d.view_with_native(None, None, (None, None), Some("BNB"))), before);
    d.with(|s| s.status.insert(rows[0].1.pool.clone(), DirectoryStatus::Unchecked));
    let v = d.view_with_native(None, None, (None, None), Some("BNB"));
    let taken = v.pools.iter().find(|p| p.pool == rows[0].1.pool).unwrap();
    assert_eq!(taken.status, DirectoryStatus::Unchecked);
}

#[test]
fn bsc_records_native_counts() {
    let init = json_file(&format!("{DATA}/initialize_pools.json"));
    let scale = json_file(&format!("{DATA}/scale.json"));
    for dex in ["uniswap-v4-bsc", "pancakeswap-infinity-clmm", "pancakeswap-infinity-lbamm-bsc"] {
        let zero = |k: &str, x: &Value| addr(x[k].as_str().unwrap()).is_zero();
        let n = init[dex].as_array().unwrap().iter().filter(|x| zero("currency0", x) && zero("hooks", x)).count();
        assert_eq!(n as u64, scale[dex]["нативных_без_крючка"].as_u64().unwrap(), "{dex}");
    }
    assert_eq!(scale["pancakeswap-infinity-clmm"]["нативных_без_крючка"], json!(363));
    for (kind, inf) in [("pancakeswap_infinity_cl", true), ("pancakeswap_infinity_bin", true), ("uniswap_v4", false), ("pancake_infinity_stable", false)] {
        let f = families::make("x-584-inf", kind).unwrap();
        assert_eq!(v4_native::applies_inf(f), inf, "{kind}");
    }
}

/// Ключ BNB/CAKE из документации PancakeSwap (pancakeswap-infinity-vs-uniswap-v4.mdx#L71-L86; PoolId — pools/key.rs тест).
fn doc_key() -> InfinityPoolKeyData {
    InfinityPoolKeyData {
        currency0: Address::ZERO,
        currency1: addr("0x0E09FaBB73Bd3Ade0a17ECC321fD13a19e81cE82"),
        hooks: addr("0x32C59D556B16DB81DFc32525eFb3CB257f7e493d"),
        manager: addr("0xa0FfB9c1CE1Fe56963B0321B32E7A0302114058b"),
        fee: 8_388_608,
        parameters: B256::from_str("0x00000000000000000000000000000000000000000000000000000000000a00c2").unwrap(),
    }
}

fn native_inf(base: &Entry, kind: &str, k: InfinityPoolKeyData) -> Entry {
    let mut e = base.clone();
    e.family = families::make("x-584-inf", kind).unwrap();
    let key = PoolKey::Infinity(k);
    e.pool.reference = PoolRef::Singleton { manager: addr("0xa0FfB9c1CE1Fe56963B0321B32E7A0302114058b"), id: key.id() };
    e.pool.kind = if kind.ends_with("bin") { PoolKind::Bin } else { e.pool.kind };
    e.pool.token0 = route_common::WBNB;
    e.pool.token1 = addr("0x0E09FaBB73Bd3Ade0a17ECC321fD13a19e81cE82");
    e.key = Some(key);
    e
}

#[tokio::test]
async fn infinity_cells_and_step() {
    let p = route_common::parts().await;
    let q = p.quoting();
    let base = q.reg.get(&PoolRef::Contract(route_common::WBNB_USDT_V2)).expect("пул записи");
    let e = native_inf(&base, "pancakeswap_infinity_cl", doc_key());
    assert!(v4_native::is_native(&e));
    let (w, cake) = (e.pool.token0, e.pool.token1);
    let amount = U256::from(10u64).pow(U256::from(18u64));
    let order = |tin, tout| Order { token_in: tin, token_out: tout, amount_in: amount, min_out: U256::from(7u8) };
    let pay = swap_v4_native::commands(&q.ctx, &e, ur::Format::Pancake, &order(w, cake), (true, true), WALLET).unwrap();
    let cmds: Vec<u8> = pay.iter().map(|(c, _)| *c).collect();
    assert_eq!(cmds, vec![ur::PERMIT2_TRANSFER_FROM, ur::UNWRAP_WETH, ur::V4_SWAP]);
    let (actions, params): (Bytes, Vec<Bytes>) = <(Bytes, Vec<Bytes>)>::abi_decode_params(&pay[2].1).unwrap();
    assert_eq!(actions.to_vec(), vec![0x0b, 0x06, 0x0f], "SETTLE(0x0), CL_SWAP_EXACT_IN_SINGLE, TAKE_ALL");
    assert_eq!(params[0], Bytes::from((Address::ZERO, ur::CONTRACT_BALANCE, false).abi_encode_params()));
    let k = doc_key();
    let head = (k.currency0, k.currency1, k.hooks, k.manager, U256::from(k.fee), k.parameters).abi_encode_params();
    assert_eq!(&params[1][32..32 + head.len()], head.as_slice(), "InfSingle: ключ пула как есть");
    let recv = swap_v4_native::commands(&q.ctx, &e, ur::Format::Pancake, &order(cake, w), (true, true), WALLET).unwrap();
    assert_eq!(recv.iter().map(|(c, _)| *c).collect::<Vec<u8>>(), vec![ur::V4_SWAP, ur::WRAP_ETH]);
    let (_, params): (Bytes, Vec<Bytes>) = <(Bytes, Vec<Bytes>)>::abi_decode_params(&recv[0].1).unwrap();
    assert_eq!(params[2], Bytes::from((Address::ZERO, ur::ADDRESS_THIS, U256::ZERO).abi_encode_params()), "TAKE(0x0)");
    for f in [ur::Format::PancakeV3, ur::Format::Uniswap20, ur::Format::Uniswap211] {
        assert!(swap_v4_native::commands(&q.ctx, &e, f, &order(w, cake), (true, true), WALLET).is_err(), "{f:?}");
    }
    let bin = native_inf(&base, "pancakeswap_infinity_bin", doc_key());
    let b = swap_v4_native::commands(&q.ctx, &bin, ur::Format::Pancake, &order(w, cake), (false, false), WALLET).unwrap();
    let (actions, _): (Bytes, Vec<Bytes>) = <(Bytes, Vec<Bytes>)>::abi_decode_params(&b[1].1).unwrap();
    assert_eq!(actions.to_vec(), vec![0x0b, 0x1c, 0x0e], "Bin: SETTLE(0x0), BIN_SWAP_EXACT_IN_SINGLE, TAKE");
    // Шаг исполнителя: без S — прежняя причина; классы 20N / 21N есть.
    let mut plain = doc_key();
    plain.hooks = Address::ZERO;
    let e = native_inf(&base, "pancakeswap_infinity_cl", plain);
    let why = entry::fits(&q.ctx, &e).unwrap_err();
    assert!(why.contains("нативная валюта") && !why.contains(SWITCH), "без S — прежняя причина: {why}");
    p.ctx.settings.set(SWITCH, Scope::Dex("x-584-inf".into()), Some(json!(true)), "тест").await.unwrap();
    assert!(!entry::fits_ok(&q.ctx, &e), "без исполнителя v7 и записи 20N — не шаг исполнителя");
    for kind in [20, 21] {
        assert!(CLASSES.contains(&Class { kind, hook: Hook::Native }));
    }
}
