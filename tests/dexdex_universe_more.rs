//! Файл: tests/dexdex_universe_more.rs
//! Что проверяет: решение 563, этап 2г DEX ↔ DEX — свои источники вселенной у видов, которые раньше попадали в неё
//! только засевом рынка, на РЕАЛЬНЫХ записанных ответах узлов и официальных справочников
//! (tests/data/first_run_dex_2026-11-26, Ethereum/Base блок записи — в самих файлах; arbitrum_fluid_t1_2026-11-20):
//! 1. PancakeSwap / Lista StableSwap — перечисление pairLength/swapPairContract (universe_registry.rs Form::SwapPairs):
//!    данные вызовов совпадают с записанными, ответы дают ровно пулы записи, монеты — coins(k) пула (stable_list.rs);
//! 2. Ring — пары обёрток фабрики переводятся на исходные монеты (universe_ring.rs map) ровно у тех пар, обе обёртки
//!    которых — канонические обёртки FewFactory своей монеты (поле canonical записи ring_directory — независимо от бота);
//! 3. Ambient — ключи индексатора GraphCache (запись pool_list) → синглтоны (CrocSwapDex, id = Market::id), натив → обёртка;
//! 4. Aqua — открытые программы записи aqua_ethereum_directory → все пары валют, оба направления, ключи не повторяются;
//! 5. Fluid DEX T1 — constantsView() пула (запись узла Arbitrum) даёт те же монеты, что справочник GeckoTerminal;
//! 6. WooFi — базовые монеты по state(монета) оракула (разбор рынка factory_ask::decode_q) совпадают с официальным
//!    IntegrationHelper.getSupportTokens() той же записи; строки «базовая → quoteToken()», пары с одним контрактом — cand.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: arb::venues::bsc_dex::pools::{universe_registry, universe_pairs, universe_ring, universe_ambient,
//! universe_aqua, universe_fluid, universe_pmm, universe_asks, stable_list, factory_ask, families, ring}, core/types/ambient.

use std::collections::{BTreeSet, HashSet};
use std::io::Read;

use alloy::sol_types::SolValue;
use alloy_primitives::{Address, B256, Bytes, U256};
use serde_json::Value;

use arb::core::types::ambient::Market;
use arb::venues::bsc_dex::directory::gt_parse::IndexedPool;
use arb::venues::bsc_dex::pools::factory_ask::{Q, decode_q};
use arb::venues::bsc_dex::pools::ring::Layout;
use arb::venues::bsc_dex::pools::universe_registry::{self as reg, Form};
use arb::venues::bsc_dex::pools::{families, stable_list, universe_ambient, universe_aqua, universe_asks, universe_fluid, universe_pairs, universe_pmm, universe_ring};

const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/first_run_dex_2026-11-26");

fn json(path: &str) -> Value {
    let mut s = String::new();
    let f = std::fs::File::open(path).expect(path);
    if path.ends_with(".gz") {
        flate2::read::GzDecoder::new(f).read_to_string(&mut s).expect("gzip");
    } else {
        std::io::BufReader::new(f).read_to_string(&mut s).expect("json");
    }
    serde_json::from_str(&s).expect("json")
}
fn addr(v: &Value) -> Address {
    v.as_str().expect("адрес").parse().expect("адрес")
}
fn bytes(v: &Value) -> Bytes {
    v.as_str().expect("байты").parse().expect("байты")
}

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

#[test]
fn aqua_programs_give_every_pair_both_ways() {
    let d = json(&format!("{DIR}/aqua_ethereum_directory.json.gz"));
    let engine = addr(&d["app"]);
    let mut keys = HashSet::new();
    let mut total = 0;
    for a in d["active"].as_array().unwrap() {
        let h: B256 = a["order"].as_str().unwrap().parse().unwrap();
        let assets: Vec<Address> = a["assets"].as_object().unwrap().keys().map(|k| k.parse().unwrap()).collect();
        let n = assets.len();
        let rows = universe_aqua::pairs("aqua", engine, h, &assets, 1);
        assert_eq!(rows.len(), n * n.saturating_sub(1), "все пары × два направления");
        for r in &rows {
            assert!(r.token0 < r.token1 && r.address == engine);
            let id = r.id.unwrap();
            let edge = |first: bool| alloy_primitives::keccak256((h, r.token0, r.token1, first).abi_encode_params());
            assert!(id == edge(false) || id == edge(true), "ключ ребра — как у кандидатов рынка (aqua::edge)");
            assert!(keys.insert(id), "ключ не повторяется");
        }
        total += rows.len();
    }
    assert!(total > 0, "в записи есть открытые программы");
}

#[test]
fn fluid_constants_view_matches_indexer_tokens() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/arbitrum_fluid_t1_2026-11-20");
    let g = json(&format!("{dir}/geckoterminal_fluid_arbitrum_page1.json"));
    let body: Value = match &g["body"] { Value::String(s) => serde_json::from_str(s).unwrap(), v => v.clone() };
    // Метка натива заменяется заданной обёрткой (dex.native_wrapped) — здесь это любой адрес, не встречающийся в записи.
    let wrapped = Address::repeat_byte(0x77);
    let coin = |id: &Value| {
        let a: Address = id.as_str().unwrap().trim_start_matches("arbitrum_").parse().unwrap();
        if a == arb::venues::bsc_dex::pools::abi_fluid::NATIVE { wrapped } else { a }
    };
    let mut checked = 0;
    for p in body["data"].as_array().unwrap() {
        let pool = addr(&p["attributes"]["address"]);
        let Ok(text) = std::fs::read_to_string(format!("{dir}/pool_{pool:#x}.json")) else { continue };
        let rec: Value = serde_json::from_str(&text).unwrap();
        let ans = Ok(bytes(&rec["constantsView"]["result"]));
        let row = universe_fluid::row("fluid", pool, &ans, wrapped, "enum", 1).expect("монеты пула");
        let rel = &p["relationships"];
        let want: BTreeSet<Address> = [coin(&rel["base_token"]["data"]["id"]), coin(&rel["quote_token"]["data"]["id"])].into();
        assert_eq!(BTreeSet::from([row.token0, row.token1]), want, "пул {pool}");
        assert_eq!(row.cand.as_deref(), Some(format!("{pool:#x}").as_str()));
        checked += 1;
    }
    assert!(checked > 10, "сверено пулов: {checked}");
}

#[test]
fn woofi_bases_by_oracle_match_official_helper() {
    let d = json(&format!("{DIR}/woofi_base.json"));
    let pool = addr(&d["woo"]);
    let calls = d["view_calls"].as_array().unwrap();
    let one = |sig: &str| calls.iter().find(|c| c["signature"] == sig).unwrap();
    let quote = Address::from_word(B256::from_slice(&bytes(&one("quoteToken()")["response"])));
    let mut bases = BTreeSet::new();
    for c in calls.iter().filter(|c| c["signature"] == "state(address)") {
        let data = bytes(&c["data"]);
        let token = Address::from_word(B256::from_slice(&data[4..36]));
        if decode_q(Q::Woo(pool), &bytes(&c["response"])).unwrap().contains(&pool) {
            bases.insert(token);
        }
    }
    let (hq, list) = <(Address, Vec<Address>)>::abi_decode_params(&bytes(&one("getSupportTokens()")["response"])).unwrap();
    assert_eq!(hq, quote, "quoteToken() контракта = встречная справочника WooFi");
    assert_eq!(bases, list.into_iter().collect(), "базовые по оракулу = официальный список IntegrationHelper");
    let bases: Vec<Address> = bases.into_iter().collect();
    let rows = universe_pmm::rows("woofi", pool, &bases, quote, 1);
    assert_eq!(rows.len(), bases.len());
    assert!(rows.iter().all(|r| r.token1 == quote && r.multi && r.cand.as_deref() == Some(format!("{pool:#x}").as_str())));
    // Те же пары, найденные вопросом по паре (universe_asks.rs rows): общий контракт — ключ с парой.
    let found: Vec<IndexedPool> = bases
        .iter()
        .map(|b| IndexedPool {
            dex_id: "woofi".into(),
            pool: format!("{pool:#x}"),
            base: *b,
            quote,
            base_symbol: String::new(),
            quote_symbol: String::new(),
            reserve_usd: None,
        })
        .collect();
    let asks = universe_asks::rows(&found, 1);
    assert!(asks.iter().all(|r| r.multi && r.cand.is_some() && r.token0 != quote && r.token1 == quote));
}
