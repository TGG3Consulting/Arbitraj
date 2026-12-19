//! Суд по критике хвостов (№8, вариант 2) — module_pin на записанных данных Ethereum: списки сборок
//! fluid-dex-lite-ethereum и motoswap-ethereum (config/first_run_dex.json, по 3 хеша); пара и модуль Motoswap —
//! снимок tests/data/first_run_dex_2026-11-26/motoswap_ethereum*.json.gz (как pools/registry_path_fixtures.rs).
//! Проверяется: без блока условия Motoswap со списком хешей строятся (DEX виден в поиске) с заготовкой UNVERIFIED;
//! подписать заготовку или хеш не из списка нельзя — проба отказывает, хеш из списка подписывается.
use super::*;
use crate::core::types::{MotoswapState, Pool, PoolRef, PoolState, VenueId};
use crate::settings::scope::Scope;
use crate::venues::bsc_dex::{exec::{motoswap_plan, plan::Order}, hashflow::recovery_tests, pools::{families, registry::Entry}};
use alloy_primitives::{Address, U256};
use flate2::read::GzDecoder;
use serde_json::Value;

fn archive(raw: &[u8]) -> Value {
    serde_json::from_reader(GzDecoder::new(raw)).unwrap()
}
fn addr(v: &Value) -> Address {
    v.as_str().unwrap().parse().unwrap()
}
fn profile(id: &str) -> Value {
    let all: Vec<Value> = serde_json::from_str(include_str!("../../../config/first_run_dex.json")).unwrap();
    all.into_iter().find(|p| p["id"] == id).unwrap()
}
fn hashes(p: &Value) -> Vec<B256> {
    p["settings"]["dex.module_runtime_hashes"].as_array().unwrap().iter().map(|h| h.as_str().unwrap().parse().unwrap()).collect()
}

#[test]
fn only_listed_verified_hash_is_signable() {
    let fluid = hashes(&profile("fluid-dex-lite-ethereum"));
    let moto = hashes(&profile("motoswap-ethereum"));
    assert_eq!((fluid.len(), moto.len()), (3, 3));
    for list in [&fluid, &moto] {
        assert_eq!(signable(list, UNVERIFIED), None, "заготовка не подписывается");
        for h in list.iter() {
            assert_eq!(signable(list, *h), Some(*h));
        }
    }
    assert_eq!(signable(&fluid, moto[0]), None, "хеш чужого списка не подписывается");
}

/// Пара Motoswap из снимка фабрики; семейство — профиль motoswap-ethereum.
fn pair(f: &'static families::Family) -> Entry {
    let a = archive(include_bytes!("../../../tests/data/first_run_dex_2026-11-26/motoswap_ethereum.json.gz"));
    let paths = archive(include_bytes!("../../../tests/data/first_run_dex_2026-11-26/motoswap_ethereum_paths.json.gz"));
    let book = &a["directory"];
    let r = &book["pairs"][0];
    let amounts = |key: &str| [0, 1].map(|n| r[key][n].as_str().unwrap().parse::<U256>().unwrap());
    let bps = |key: &str| u16::try_from(book[key].as_u64().unwrap()).unwrap();
    let tokens = [addr(&r["tokens"][0]), addr(&r["tokens"][1])];
    let state = MotoswapState {
        sides: None,
        path_module: Some(addr(&paths["module"])),
        fee_router_frozen: book["fee_router_frozen"].as_bool().unwrap(),
        reserves: amounts("reserves"),
        balances: amounts("balances"),
        lp_bps: bps("lp_bps"),
        protocol_bps: bps("protocol_bps"),
        creator_bps: bps("creator_bps"),
        creators: [0usize, 1].iter().filter(|n| !addr(&book["tokens"][r["tokens"][**n].as_str().unwrap()]["creator"]).is_zero()).count() as u8,
        fee_on_output: [0, 1].map(|n| r["fee_on_output"][n].as_bool().unwrap()),
    };
    let block = a["block"].as_u64().unwrap();
    Entry {
        family: f,
        pool: Pool {
            venue: VenueId("eth_dex".into()),
            family: f.id.into(),
            kind: f.kind,
            reference: PoolRef::Contract(addr(&r["pool"])),
            token0: tokens[0],
            token1: tokens[1],
            fee_pips: None,
            tick_spacing: None,
            bin_step: None,
            hooks: None,
            state: PoolState::Motoswap(Box::new(state)),
            block,
            received_at: chrono::Utc::now(),
        },
        ticker: String::new(),
        coin: tokens[0],
        usdt: tokens[1],
        key: None,
        ticks: None,
        bins: None,
        synced_block: block,
        synced_log: None,
        valid: true,
        asleep: false,
        state_gen: 0,
    }
}

#[tokio::test]
async fn motoswap_list_visible_without_block_but_unverified_hash_is_not_signed() {
    let p = profile("motoswap-ethereum");
    let paths = archive(include_bytes!("../../../tests/data/first_run_dex_2026-11-26/motoswap_ethereum_paths.json.gz"));
    let f = families::make(p["id"].as_str().unwrap(), p["settings"]["dex.kind"].as_str().unwrap()).unwrap();
    let dir = recovery_tests::directory("module-pin", 1);
    let parts = recovery_tests::parts(&dir, 1, addr(&paths["owner"])).await;
    let ctx = &parts.ctx;
    let scope = Scope::Dex(f.id.into());
    for (k, v) in p["settings"].as_object().unwrap() {
        ctx.settings.set(k, scope.clone(), Some(v.clone()), "test").await.unwrap();
    }
    ctx.settings.set("dex.router", scope.clone(), Some(paths["module"].clone()), "test").await.unwrap();
    ctx.settings.set("dex.deadline_s", Scope::Venue(ctx.venue().0), Some(serde_json::json!(60)), "test").await.unwrap();
    let e = pair(f);
    let module = addr(&paths["module"]);
    assert_eq!(motoswap_plan::graph_target(ctx, &e).map(|(_, a)| a), Some(module));
    // Без блока (котировка не финальная) — условия есть, хеш — заготовка: DEX со списком из 3 сборок виден в поиске.
    let t = motoswap_plan::terms(ctx, &e, e.pool.token0, module, None).await.unwrap();
    assert_eq!(t.module_hash, Some(UNVERIFIED));
    let order = Order { token_in: e.pool.token0, token_out: e.pool.token1, amount_in: U256::from(1_000_000u64), min_out: U256::ONE };
    let owner = addr(&paths["owner"]);
    for pin in [UNVERIFIED, hashes(&profile("fluid-dex-lite-ethereum"))[0]] {
        let err = motoswap_plan::probe(ctx, &e, &order, owner, (0, Some(pin))).unwrap_err();
        assert!(err.message.contains("проверенный по коду модуля на блоке"), "{}", err.message);
    }
}
