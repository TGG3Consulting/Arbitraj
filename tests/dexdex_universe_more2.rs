//! Файл: tests/dexdex_universe_more2.rs
//! Что проверяет: решение 563, этап 2г DEX ↔ DEX, часть 2 (часть 1 — tests/dexdex_universe_more.rs), на РЕАЛЬНЫХ записях:
//! 4. Aqua — открытые программы записи aqua_ethereum_directory → все пары валют, оба направления, ключи не повторяются;
//! 5. Fluid DEX T1 — constantsView() пула (запись узла Arbitrum) даёт те же монеты, что справочник GeckoTerminal;
//! 6. WooFi — базовые монеты по state(монета) оракула (разбор рынка factory_ask::decode_q) совпадают с официальным
//!    IntegrationHelper.getSupportTokens() той же записи; строки «базовая → quoteToken()», пары с одним контрактом — cand.
//!
//! Кто вызывает: cargo test.
//! От чего зависит: tests/universe_more_common, arb::venues::bsc_dex::pools::{universe_aqua, universe_fluid,
//! universe_pmm, universe_asks, factory_ask, abi_fluid}, directory/gt_parse.

mod universe_more_common;

use std::collections::{BTreeSet, HashSet};

use alloy::sol_types::SolValue;
use alloy_primitives::{Address, B256};
use serde_json::Value;

use arb::venues::bsc_dex::directory::gt_parse::IndexedPool;
use arb::venues::bsc_dex::pools::factory_ask::{Q, decode_q};
use arb::venues::bsc_dex::pools::{universe_aqua, universe_asks, universe_fluid, universe_pmm};
use universe_more_common::{DIR, addr, bytes, json};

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
