//! Файл: tests/dexdex_universe_more.rs
//! Что проверяет: решение 563, этап 2г DEX ↔ DEX — свои источники вселенной у видов, которые раньше были в ней только
//! засевом рынка, на РЕАЛЬНЫХ записанных ответах (tests/data/first_run_dex_2026-11-26), часть 1:
//! 1. PancakeSwap / Lista StableSwap — перечисление pairLength/swapPairContract (universe_registry.rs Form::SwapPairs):
//!    данные вызовов совпадают с записанными, ответы дают ровно пулы записи, монеты — coins(k) пула (stable_list.rs);
//! 2. Ring — пары обёрток фабрики переводятся на исходные монеты (universe_ring.rs map) ровно у тех пар, обе обёртки
//!    которых — канонические обёртки FewFactory своей монеты (поле canonical записи ring_directory — независимо от бота);
//! 3. Ambient — ключи индексатора GraphCache (запись pool_list) → синглтоны (CrocSwapDex, id = Market::id), натив → обёртка.
//!
//! Часть 2 (Aqua, Fluid, WooFi) — tests/dexdex_universe_more2.rs.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/universe_more_common, arb::venues::bsc_dex::pools::{universe_registry, universe_pairs,
//! universe_ring, universe_ambient, stable_list, families, ring}, core/types/ambient.

mod universe_more_common;

use std::collections::{BTreeSet, HashSet};

use alloy_primitives::{Address, B256, Bytes, U256};
use serde_json::Value;

use arb::core::types::ambient::Market;
use arb::venues::bsc_dex::pools::ring::Layout;
use arb::venues::bsc_dex::pools::universe_registry::{self as reg, Form};
use arb::venues::bsc_dex::pools::{families, stable_list, universe_ambient, universe_pairs, universe_ring};
use universe_more_common::{DIR, addr, bytes, json};

#[test]
fn stable_factories_enumerate_by_swap_pair_contract() {
    for (file, kind, pools_key, coins_key) in [
        ("lista_stable_ethereum.json", "lista_stableswap", "pools", "tokens"),
        ("pancake_stable_ethereum.json", "pancake_stableswap", "markets", "coins"),
    ] {
        let d = json(&format!("{DIR}/{file}"));
        let calls = d["calls"].as_array().unwrap();
        let factory = addr(&d["factory"]);
        let by = |sig: &'static str| calls.iter().filter(move |c| c["signature"] == sig);
        let count = by("pairLength()").next().expect("pairLength записан");
        assert_eq!(reg::count_call(Form::SwapPairs), bytes(&count["data"]), "{file}: вызов счётчика");
        let n: u64 = U256::from_be_slice(&bytes(&count["response"])).to();
        let listed: Vec<&Value> = by("swapPairContract(uint256)").filter(|c| addr(&c["to"]) == factory).collect();
        assert_eq!(listed.len() as u64, n, "{file}: записаны все индексы");
        let want: Vec<Bytes> = reg::item_calls(Form::SwapPairs, factory, 0, n).into_iter().map(|c| c.1).collect();
        let got: Vec<Bytes> = listed.iter().map(|c| bytes(&c["data"])).collect();
        assert_eq!(want, got, "{file}: вызовы swapPairContract(i)");
        let answers: Vec<Result<Bytes, String>> = listed.iter().map(|c| Ok(bytes(&c["response"]))).collect();
        let pools = reg::items(Form::SwapPairs, &answers);
        let rec: BTreeSet<Address> = d[pools_key].as_array().unwrap().iter().map(|p| addr(&p["pool"])).collect();
        assert_eq!(pools.iter().copied().collect::<BTreeSet<_>>(), rec, "{file}: пулы перечисления = пулы записи");
        let f = families::make("universe_test_stable", kind).expect("вид");
        for p in d[pools_key].as_array().unwrap() {
            let pool = addr(&p["pool"]);
            let coins: Vec<&Value> = by("coins(uint256)").filter(|c| addr(&c["to"]) == pool).collect();
            let tc = reg::token_calls(f, pool);
            for (i, c) in coins.iter().enumerate() {
                assert_eq!(tc[i].1, bytes(&c["data"]), "{file}: coins({i}) пула {pool}");
            }
            let a: Vec<Result<Bytes, String>> = coins.iter().map(|c| Ok(bytes(&c["response"]))).collect();
            let t = stable_list::tokens(f.proto, &a).expect("монеты пула");
            let want: Vec<Address> = p[coins_key].as_array().unwrap().iter().map(addr).collect();
            assert_eq!(t, want, "{file}: монеты пула {pool}");
            let rows = universe_pairs::of(f.id, pool, &t, "enum", 1);
            assert_eq!(rows.len(), 1, "{file}: пул двух монет — одна запись");
        }
    }
}

#[test]
fn ring_pairs_map_to_underlying_like_market() {
    let d = json(&format!("{DIR}/ring_directory.json"));
    let b = |k: &str| d[k].as_str().unwrap().parse::<B256>().unwrap();
    let layout = Layout {
        factory: addr(&d["factory"]),
        few: addr(&d["few"]),
        pair_init: b("pair_init"),
        wrapper_init: b("wrapper_init"),
        pair_runtime: B256::ZERO,
        wrapper_runtime: B256::ZERO,
        multicall: Address::ZERO,
        direct: Vec::new(),
        native: Address::ZERO,
        quoter: Address::ZERO,
        router: Address::ZERO,
        permit: Address::ZERO,
        infrastructure: [B256::ZERO; 6],
        unwrap_command: false,
    };
    let tokens = d["tokens"].as_object().unwrap();
    // token() без ответа (в записи asset = null, reason no_underlying — обычный ERC-20, не обёртка) — не в карте, как
    // откат вызова у universe_ring::answers.
    let under = tokens
        .iter()
        .filter(|(_, t)| t["asset"].is_string())
        .map(|(w, t)| (w.parse::<Address>().unwrap(), addr(&t["asset"])))
        .collect();
    let canonical = |w: &Address| tokens.get(&format!("{w:#x}")).is_some_and(|t| t["canonical"].is_string() && addr(&t["canonical"]) == *w);
    let mut rows = Vec::new();
    let mut expect = BTreeSet::new();
    for r in d["rows"].as_array().unwrap() {
        let w: Vec<Address> = r["wrappers"].as_array().unwrap().iter().map(addr).collect();
        let pool = addr(&r["pool"]);
        if canonical(&w[0]) && canonical(&w[1]) {
            expect.insert(pool);
        }
        rows.push(arb::venues::bsc_dex::pools::universe_store::UniPool {
            family: "ring".into(),
            address: pool,
            token0: w[0],
            token1: w[1],
            source: "enum".into(),
            block: 0,
            live: true,
            id: None,
            multi: false,
            cand: None,
        });
    }
    let got = universe_ring::map(&layout, rows, &under);
    assert!(!expect.is_empty(), "в записи есть пары канонических обёрток");
    assert_eq!(got.iter().map(|p| p.address).collect::<BTreeSet<_>>(), expect);
    for p in &got {
        let asset = |a: Address| tokens.values().any(|t| t["asset"].is_string() && addr(&t["asset"]) == a);
        assert!(p.token0 < p.token1 && asset(p.token0) && asset(p.token1), "исходные монеты обёрток, не сами обёртки");
        assert!(layout.check_pool(p.address, layout_fw(&d, p.address, 0), layout_fw(&d, p.address, 1)), "адрес пары — CREATE2 фабрики");
        assert_eq!(p.cand.as_deref(), Some(format!("{:#x}", p.address).as_str()));
    }
}

/// Обёртка `k` пары `pool` из записи. Паника — пары нет.
fn layout_fw(d: &Value, pool: Address, k: usize) -> Address {
    let r = d["rows"].as_array().unwrap().iter().find(|r| addr(&r["pool"]) == pool).unwrap();
    addr(&r["wrappers"][k])
}

#[test]
fn ambient_index_keys_become_singletons() {
    let idx = json(&format!("{DIR}/ambient_ethereum_index.json"));
    let w = json(&format!("{DIR}/ambient_ethereum_wallet.json.gz"));
    let (dex, wrapped) = (addr(&w["manifest"]["exchange"]), addr(&w["manifest"]["wrapped"]));
    let markets: Vec<Market> = idx["markets"]
        .as_array()
        .unwrap()
        .iter()
        .map(|m| Market { base: addr(&m[0]), quote: addr(&m[1]), index: U256::from(m[2].as_u64().unwrap()) })
        .collect();
    let rows = universe_ambient::rows("ambient", dex, &markets, wrapped, 1);
    assert_eq!(rows.len(), markets.iter().filter(|m| m.tokens(wrapped).is_some()).count());
    assert!(markets.iter().any(|m| m.base.is_zero()), "в записи есть рынки нативного ETH");
    let ids: HashSet<B256> = rows.iter().map(|r| r.id.unwrap()).collect();
    assert_eq!(ids.len(), rows.len(), "ключи рынков не повторяются");
    for (r, m) in rows.iter().zip(markets.iter().filter(|m| m.tokens(wrapped).is_some())) {
        assert_eq!((r.address, r.id), (dex, Some(m.id())));
        assert!(r.token0 < r.token1 && !r.token0.is_zero());
        assert!(!m.base.is_zero() || r.token0 == wrapped || r.token1 == wrapped, "натив → обёртка");
    }
}
