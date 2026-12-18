//! Файл: tests/dexdex_universe_kinds.rs
//! Что проверяет: решение 563, этап 2в DEX ↔ DEX — вселенная пулов всех видов сети, на РЕАЛЬНЫХ ответах узлов:
//! 1. Предотбор синглтонов по состоянию вида (pools/universe_state.rs): на записи PancakeSwap Infinity CL
//!    (tests/data/hook_pools_2026-11-16 — getSlot0 и getLiquidity менеджера, ответы как есть) разбор cl_of = виртуальные
//!    резервы L·2^96/√P и L·√P/2^96; обмен «постоянное произведение на виртуальных резервах» с комиссией slot0 даёт
//!    выход CLQuoter с точностью 1e-6 у всех вызовов, где сумма целиком в одном тике (наш шаг V4 = квотеру до wei) —
//!    то есть оценка ликвидности синглтона сравнима с балансами пары V2 предотбора.
//! 2. Многотокенный пул → пары (pools/universe_registry.rs tokens, universe_pairs.rs): на записи coins(k) пула Ellipsis
//!    и getToken(k) пула Nerve (tests/data/stable_list_2026-11-15, BSC блок 133736969) — монеты пула до первого отката,
//!    запись вселенной на каждую пару (multi, разные ключи).
//! 3. Перечисление по состоянию: выбор функции, что ответила (registry::pick) — на записи коллектора
//!    tools/bsc_record/dexdex_universe.py --registry (до записи — #[ignore], dev-2c.md).
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/hook_pools_common, arb::venues::bsc_dex::pools::{universe_state, universe_registry,
//! universe_pairs, families}, arb::venues::bsc_dex::quote::pool_quote (swap_fee).

mod hook_pools_common;

use std::collections::BTreeMap;

use alloy_primitives::{Bytes, U256};
use serde_json::Value;

use arb::venues::bsc_dex::pools::{families, universe_pairs, universe_registry, universe_state};
use arb::venues::bsc_dex::quote::pool_quote::swap_fee;
use hook_pools_common::{DIR, load, one_step};

/// Сырые ответы записи hook_pools: (PoolId, блок, селектор) → байты ответа.
fn raw_answers() -> BTreeMap<(String, u64, String), Bytes> {
    let f = std::fs::File::open(format!("{DIR}/rpc.json.zst")).expect("запись");
    let all: Vec<Value> = serde_json::from_reader(zstd::Decoder::new(f).expect("zstd")).expect("json");
    let mut out = BTreeMap::new();
    for v in all.iter().filter(|v| v["method"] == "eth_call") {
        let data = v["params"][0]["data"].as_str().unwrap();
        let Some(res) = v["result"].as_str() else { continue };
        if data.len() < 74 {
            continue;
        }
        let b = u64::from_str_radix(v["params"][1].as_str().unwrap().trim_start_matches("0x"), 16).unwrap();
        let id = format!("0x{}", &data[10..74]).to_lowercase();
        out.insert((id, b, data[..10].to_string()), Bytes::from(alloy_primitives::hex::decode(res).unwrap()));
    }
    out
}

#[test]
fn singleton_cl_virtual_reserves_match_quoter_within_tick() {
    let rec = load();
    let raw = raw_answers();
    let mut decoded = 0;
    for (id, p) in &rec.pools {
        for (b, s) in &p.at {
            let get = |sel: &str| raw.get(&(id.clone(), *b, sel.to_string())).cloned();
            let (Some(s0), Some(l)) = (get("0xc815641c"), get("0xfa6793d5")) else { continue };
            let got = universe_state::cl_of(&[Ok(s0), Ok(l)]).expect("ответы записи разбираются");
            assert_eq!(got, universe_state::cl_amounts(s.sqrt, s.liquidity), "{id} блок {b}");
            decoded += 1;
        }
    }
    assert!(decoded > 30, "разобрано состояний: {decoded}");
    let mut compared = 0;
    for q in &rec.quotes {
        let Ok(remote) = q.out else { continue };
        let s = &rec.pools[&q.pool].at[&q.block];
        let fee = swap_fee(s.protocol_fee, s.lp_fee, q.zero_for_one);
        let (ours, whole) = one_step(s, q.zero_for_one, q.amount, fee);
        if !whole || ours != remote || remote.is_zero() {
            continue;
        }
        let (x, y) = universe_state::cl_amounts(s.sqrt, s.liquidity);
        let (rin, rout) = if q.zero_for_one { (x, y) } else { (y, x) };
        let less = q.amount * U256::from(1_000_000 - fee) / U256::from(1_000_000u32);
        let v2 = rout * less / (rin + less);
        let diff = if v2 > remote { v2 - remote } else { remote - v2 };
        assert!(diff * U256::from(1_000_000u32) <= remote, "{} {:?}: на виртуальных {v2}, квотер {remote}", q.pool, q.block);
        compared += 1;
    }
    assert!(compared > 50, "сравнено вызовов квотера: {compared}");
}

/// Ответы записи stable_list по префиксу имени вызова («ellipsis coins», «nerve getToken»).
fn answers(prefix: &str) -> (alloy_primitives::Address, Vec<arb::venues::bsc_dex::pools::universe_enum::Answer>) {
    let v: Value = serde_json::from_str(&std::fs::read_to_string("tests/data/stable_list_2026-11-15/token_calls.json").unwrap()).unwrap();
    let mut pool = None;
    let mut out = Vec::new();
    for c in v["calls"].as_array().unwrap().iter().filter(|c| c["name"].as_str().unwrap().starts_with(prefix)) {
        pool = Some(c["request"]["params"][0]["to"].as_str().unwrap().parse().unwrap());
        out.push(match c["response"]["result"].as_str() {
            Some(r) => Ok(Bytes::from(alloy_primitives::hex::decode(r).unwrap())),
            None => Err(c["response"]["error"].to_string()),
        });
    }
    (pool.expect("вызовы есть"), out)
}

#[test]
fn multi_token_pool_gives_pair_records() {
    for (prefix, kind) in [("ellipsis coins", "curve_stableswap"), ("nerve getToken", "saddle_stableswap")] {
        let f = families::make(kind, kind).unwrap();
        let (pool, a) = answers(prefix);
        assert_eq!(universe_registry::token_calls(f, pool).len(), a.len(), "{kind}: вызовы как в записи");
        let t = universe_registry::tokens(f, &a);
        assert!(t.len() >= 3, "{kind}: монет пула {}", t.len());
        let pairs = universe_pairs::of(f.id, pool, &t, "enum", 133736969);
        assert_eq!(pairs.len(), t.len() * (t.len() - 1) / 2, "{kind}");
        assert!(pairs.iter().all(|p| p.multi && p.token0 < p.token1 && p.address == pool));
        let keys: std::collections::HashSet<String> = pairs.iter().map(|p| p.key()).collect();
        assert_eq!(keys.len(), pairs.len(), "{kind}: ключи пар разные");
    }
}

#[test]
#[ignore = "нужна запись с сервера: tools/bsc_record/dexdex_universe.py … --registry «вид фабрика» (dev-2c.md)"]
fn registry_form_is_the_one_that_answered() {
    let dir = std::fs::read_dir("tests/data")
        .unwrap()
        .filter_map(|e| e.ok())
        .find(|e| e.file_name().to_string_lossy().starts_with("dexdex_universe_"))
        .expect("запись tests/data/dexdex_universe_<сеть>_<дата>/ не найдена");
    let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.path().join("record.json")).unwrap()).unwrap();
    for item in v["registry"].as_array().unwrap() {
        let out = alloy_primitives::hex::decode(item["counts"]["result"].as_str().unwrap()).unwrap();
        let a = arb::venues::bsc_dex::node::multicall::decode(&out, universe_registry::FORMS.len()).unwrap();
        let got = universe_registry::pick(&a).map(|(f, n)| (format!("{f:?}"), n));
        let want = item["answered"].as_str().map(|f| (f.to_string(), item["count"].as_u64().unwrap()));
        assert_eq!(got, want, "{}", item["kind"]);
    }
}
